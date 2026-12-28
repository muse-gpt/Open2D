//! Native layered SVG importer.
//!
//! Rasterizes each top-level SVG element (or single wrapper `<g>`'s children) into
//! its own editable Open2D layer using Boost's native `media-svg` rasterizer
//! (`rasterize_svg_rgba_sized` for non-square canvases). `<style>` CSS rules for
//! simple tag / `.class` / `#id` selectors are inlined into presentation attributes
//! first. SMIL and unsupported features are reported honestly; no external renderer
//! or converter is used.

use crate::model::{BitmapAsset, Element, Layer, Transform};

use super::{
    ImportAssetRequest, ImportAssetResult, ImportReport, Open2dError, ResourceLoader,
    add_loss, highest_level, levels_for, new_project, verify_roundtrip,
};

pub(super) fn is_svg_bytes(bytes: &[u8]) -> bool {
    match std::str::from_utf8(&bytes[..bytes.len().min(4096)]) {
        Ok(s) => {
            let t = s.trim_start_matches('\u{feff}').trim_start();
            (t.starts_with('<') && t.contains("<svg")) && t.contains("<svg")
        }
        Err(_) => false,
    }
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let kstart = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        if i == kstart {
            i += 1;
            continue;
        }
        let key = s[kstart..i].to_owned();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vstart = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                out.push((key, s[vstart..i].to_owned()));
                if i < b.len() {
                    i += 1;
                }
            } else {
                let vstart = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                out.push((key, s[vstart..i].to_owned()));
            }
        }
    }
    out
}

fn attr_of<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

struct RawTag {
    start: usize,
    end: usize,
    name: String,
    close: bool,
    self_close: bool,
    raw: String,
}

fn scan_tags(svg: &str) -> Vec<RawTag> {
    let mut out = Vec::new();
    let b = svg.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if svg[i..].starts_with("<!--") {
            if let Some(e) = svg[i + 4..].find("-->") {
                i += 4 + e + 3;
                continue;
            } else {
                break;
            }
        }
        if svg[i..].starts_with("<![CDATA[") {
            if let Some(e) = svg[i + 9..].find("]]>") {
                i += 9 + e + 3;
                continue;
            } else {
                break;
            }
        }
        let mut j = i + 1;
        let mut quote: Option<u8> = None;
        while j < b.len() {
            let c = b[j];
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == b'"' || c == b'\'' => quote = Some(c),
                None if c == b'>' => break,
                None => {}
            }
            j += 1;
        }
        if j >= b.len() {
            break;
        }
        let inner = &svg[i + 1..j];
        let trimmed = inner.trim();
        if trimmed.starts_with('?') || trimmed.starts_with('!') {
            i = j + 1;
            continue;
        }
        let close = trimmed.starts_with('/');
        let body = trimmed.trim_start_matches('/');
        let self_close = !close && body.trim_end().ends_with('/');
        let name = body.trim_end_matches('/').split_whitespace().next().unwrap_or("").to_owned();
        out.push(RawTag { start: i, end: j + 1, name, close, self_close, raw: svg[i..j + 1].to_owned() });
        i = j + 1;
    }
    out
}

struct TopLayerFrag {
    label: String,
    body: String,
    opacity: f32,
    skipped_invisible: bool,
}

fn non_visual(tag: &str) -> bool {
    matches!(tag, "defs" | "style" | "title" | "desc" | "metadata")
}

fn frag_opacity_and_attrs(body: &str) -> (f32, Vec<(String, String)>, String) {
    let tags = scan_tags(body);
    if let Some(first) = tags.first() {
        let inner = first.raw.trim_start_matches('<').trim_end_matches('>').trim_end_matches('/').trim();
        let after_name = inner.find(char::is_whitespace).map(|i| &inner[i..]).unwrap_or("");
        let attrs = parse_attrs(after_name);
        let opacity = attr_of(&attrs, "opacity").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0).clamp(0.0, 1.0);
        let invisible = attr_of(&attrs, "display") == Some("none") || attr_of(&attrs, "visibility") == Some("hidden") || opacity <= 0.0001;
        let tag_name = &first.name;
        let mut rebuilt = format!("<{tag_name}");
        for (k, v) in &attrs {
            if k != "opacity" && k != "display" && k != "visibility" {
                rebuilt.push_str(&format!(" {k}=\"{v}\""));
            }
        }
        if first.self_close {
            rebuilt.push_str("/>");
            return (if invisible { 0.0 } else { opacity }, attrs, rebuilt);
        }
        if let Some(open_end) = body.find('>') {
            rebuilt.push('>');
            rebuilt.push_str(&body[open_end + 1..]);
        }
        return (if invisible { 0.0 } else { opacity }, attrs, rebuilt);
    }
    (1.0, Vec::new(), body.to_owned())
}

fn extract_children_of_g(body: &str, inherited_opacity: f32) -> Vec<TopLayerFrag> {
    // Strip outer <g ...> and </g>, scan direct children.
    let tags = scan_tags(body);
    let mut frags = Vec::new();
    if tags.len() < 2 {
        return frags;
    }
    let mut depth = 0i32;
    let mut cur_start: Option<(usize, String)> = None;
    for t in &tags {
        if t.close {
            depth -= 1;
            if depth == 1 {
                if let Some((st, name)) = cur_start.take() {
                    let frag = body[st..t.end].to_owned();
                    let (op, _, clean) = frag_opacity_and_attrs(&frag);
                    let child_attrs_label = label_for(&frag, &name, frags.len());
                    let total_op = (op * inherited_opacity).clamp(0.0, 1.0);
                    let invisible = op <= 0.0001;
                    frags.push(TopLayerFrag { label: child_attrs_label, body: clean, opacity: total_op, skipped_invisible: invisible });
                }
            }
            continue;
        }
        if depth == 1 {
            if t.self_close {
                let frag = t.raw.clone();
                let (op, _, clean) = frag_opacity_and_attrs(&frag);
                let lbl = label_for(&frag, &t.name, frags.len());
                let invisible = op <= 0.0001;
                frags.push(TopLayerFrag { label: lbl, body: clean, opacity: (op * inherited_opacity).clamp(0.0, 1.0), skipped_invisible: invisible });
            } else {
                cur_start = Some((t.start, t.name.clone()));
            }
        }
        if !t.self_close {
            depth += 1;
        }
    }
    frags
}

fn label_for(frag: &str, tag_name: &str, idx: usize) -> String {
    let tags = scan_tags(frag);
    if let Some(first) = tags.first() {
        let inner = first.raw.trim_start_matches('<').trim_end_matches('>').trim_end_matches('/').trim();
        let after_name = inner.find(char::is_whitespace).map(|i| &inner[i..]).unwrap_or("");
        let attrs = parse_attrs(after_name);
        if let Some(id) = attr_of(&attrs, "id") {
            if !id.is_empty() {
                return id.to_owned();
            }
        }
    }
    format!("{tag_name}-{}", idx + 1)
}

fn parse_css_rules(css: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut rules = Vec::new();
    let mut cleaned = String::new();
    let mut rest = css;
    while let Some(pos) = rest.find("/*") {
        cleaned.push_str(&rest[..pos]);
        if let Some(end) = rest[pos + 2..].find("*/") {
            rest = &rest[pos + 2 + end + 2..];
        } else {
            rest = "";
            break;
        }
    }
    cleaned.push_str(rest);
    for block in cleaned.split('}') {
        let Some((sel_part, decls)) = block.split_once('{') else { continue };
        for sel in sel_part.split(',') {
            let s = sel.trim();
            if s.is_empty() || s.contains(' ') || s.contains('>') || s.contains(':') {
                continue;
            }
            let mut props = Vec::new();
            for decl in decls.split(';') {
                if let Some((k, v)) = decl.split_once(':') {
                    props.push((k.trim().to_owned(), v.trim().to_owned()));
                }
            }
            if !props.is_empty() {
                rules.push((s.to_owned(), props));
            }
        }
    }
    rules
}

fn inline_css(frag: &str, rules: &[(String, Vec<(String, String)>)]) -> String {
    if rules.is_empty() {
        return frag.to_owned();
    }
    let tags = scan_tags(frag);
    let mut inserts: Vec<(usize, String)> = Vec::new();
    for t in &tags {
        if t.close || t.name.starts_with('!') {
            continue;
        }
        let inner = t.raw.trim_start_matches('<').trim_end_matches('>').trim_end_matches('/').trim();
        let after_name = inner.find(char::is_whitespace).map(|i| &inner[i..]).unwrap_or("");
        let attrs = parse_attrs(after_name);
        let existing: std::collections::BTreeSet<String> = attrs.iter().map(|(k, _)| k.clone()).collect();
        let style_str = attr_of(&attrs, "style").unwrap_or("");
        let mut style_props: Vec<(String, String)> = Vec::new();
        for part in style_str.split(';') {
            if let Some((k, v)) = part.split_once(':') {
                style_props.push((k.trim().to_owned(), v.trim().to_owned()));
            }
        }
        let classes: Vec<&str> = attr_of(&attrs, "class").unwrap_or("").split_whitespace().collect();
        let id = attr_of(&attrs, "id").unwrap_or("");
        let mut additions: Vec<(String, String)> = Vec::new();
        for (sel, props) in rules {
            let matches = if let Some(cls) = sel.strip_prefix('.') {
                classes.contains(&cls)
            } else if let Some(iid) = sel.strip_prefix('#') {
                iid == id
            } else {
                sel == &t.name
            };
            if matches {
                for (k, v) in props {
                    if !existing.contains(k) && !style_props.iter().any(|(sk, _)| sk == k) && !additions.iter().any(|(ak, _)| ak == k) {
                        additions.push((k.clone(), v.clone()));
                    }
                }
            }
        }
        if !additions.is_empty() {
            let extra = additions.iter().map(|(k, v)| format!(" {k}=\"{v}\"")).collect::<String>();
            let insert_pos = if t.self_close { t.end - 2 } else { t.end - 1 };
            inserts.push((insert_pos, extra));
        }
    }
    let mut out = frag.to_owned();
    for (pos, extra) in inserts.into_iter().rev() {
        out.insert_str(pos, &extra);
    }
    out
}

pub(super) fn import_svg(
    bytes: &[u8],
    main_name: &str,
    _main_dir: &str,
    _loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let text = std::str::from_utf8(bytes).map_err(|e| Open2dError::invalid_input(format!("SVG is not valid UTF-8 XML: {e}")))?;
    if !is_svg_bytes(bytes) {
        return Err(Open2dError::invalid_input("Input does not contain an <svg> root element"));
    }
    let all_tags = scan_tags(text);
    let Some(root_tag) = all_tags.iter().find(|t| t.name == "svg" && !t.close) else {
        return Err(Open2dError::invalid_input("SVG document has no <svg> root tag"));
    };
    let root_inner = root_tag.raw.trim_start_matches('<').trim_end_matches('>').trim_end_matches('/').trim();
    let after_svg = root_inner.find(char::is_whitespace).map(|i| &root_inner[i..]).unwrap_or("");
    let root_attrs = parse_attrs(after_svg);

    let view_box = attr_of(&root_attrs, "viewBox").or_else(|| attr_of(&root_attrs, "viewbox")).map(|s| s.to_owned());
    let num_attr = |key: &str| -> Option<f32> {
        attr_of(&root_attrs, key).and_then(|v| {
            let digits: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-' || *c == '+').collect();
            digits.parse::<f32>().ok().filter(|f| *f > 0.0)
        })
    };
    let vb_dims = view_box.as_ref().and_then(|vb| {
        let parts: Vec<f32> = vb.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|p| p.parse::<f32>().ok()).collect();
        if parts.len() == 4 && parts[2] > 0.0 && parts[3] > 0.0 { Some((parts[2], parts[3])) } else { None }
    });
    let canvas_w_f = num_attr("width").or_else(|| vb_dims.map(|d| d.0)).unwrap_or(512.0);
    let canvas_h_f = num_attr("height").or_else(|| vb_dims.map(|d| d.1)).unwrap_or(512.0);
    let canvas_w = request.width.unwrap_or(canvas_w_f.round().max(16.0) as u32).clamp(1, 8192);
    let canvas_h = request.height.unwrap_or(canvas_h_f.round().max(16.0) as u32).clamp(1, 8192);
    let viewbox_str = view_box.unwrap_or_else(|| format!("0 0 {canvas_w} {canvas_h}"));

    // Collect top-level elements inside <svg>...</svg> (root <svg> itself is depth 1).
    let mut depth = 1i32;
    let mut cur_start: Option<(usize, String)> = None;
    let mut top_bodies: Vec<(String, String)> = Vec::new(); // (tag_name, raw_body)
    let mut defs_xml = String::new();
    let mut css_text = String::new();

    for t in &all_tags {
        if t.start < root_tag.end {
            continue;
        }
        if t.close {
            depth -= 1;
            if depth == 0 {
                break;
            }
            if depth == 1 {
                if let Some((st, name)) = cur_start.take() {
                    let slice = text[st..t.end].to_owned();
                    if name == "defs" {
                        defs_xml.push_str(&slice);
                    } else if name == "style" {
                        if let Some(gt) = slice.find('>') {
                            if let Some(lt) = slice.rfind("</") {
                                css_text.push_str(&slice[gt + 1..lt]);
                            }
                        }
                    } else if !non_visual(&name) {
                        top_bodies.push((name, slice));
                    }
                }
            }
            continue;
        }
        if depth == 1 {
            if t.self_close {
                if t.name == "defs" {
                    defs_xml.push_str(&t.raw);
                } else if !non_visual(&t.name) {
                    top_bodies.push((t.name.clone(), t.raw.clone()));
                }
            } else {
                cur_start = Some((t.start, t.name.clone()));
            }
        }
        if !t.self_close {
            depth += 1;
        }
    }

    if top_bodies.is_empty() {
        return Err(Open2dError::invalid_input("SVG contains no top-level renderable elements (only defs/metadata or empty document)"));
    }

    let css_rules = parse_css_rules(&css_text);
    let mut top_frags: Vec<TopLayerFrag> = Vec::new();
    if top_bodies.len() == 1 && top_bodies[0].0 == "g" {
        // Unwrap a single outer grouping layer (Illustrator/Inkscape style) into per-child layers.
        let wrapper = &top_bodies[0].1;
        let (wrap_op, _, clean_wrap) = frag_opacity_and_attrs(wrapper);
        let wrap_tags = scan_tags(&clean_wrap);
        let wrap_open_raw = wrap_tags.first().map(|t| t.raw.clone()).unwrap_or_else(|| "<g>".to_owned());
        for child in extract_children_of_g(&clean_wrap, wrap_op) {
            let wrapped = format!("{wrap_open_raw}{}{}", child.body, close_tag_of(&wrap_open_raw));
            top_frags.push(TopLayerFrag { label: child.label, body: wrapped, opacity: child.opacity, skipped_invisible: child.skipped_invisible });
        }
    } else {
        for (name, body) in &top_bodies {
            let lbl = label_for(body, name, top_frags.len());
            let (op, _, clean) = frag_opacity_and_attrs(body);
            top_frags.push(TopLayerFrag { label: lbl, body: clean, opacity: op, skipped_invisible: op <= 0.0001 });
        }
    }

    let mut project = new_project(main_name, canvas_w, canvas_h, 24, 1, false)?;
    project.name = main_name.to_owned();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    let mut assets = Vec::new();
    let mut elements = Vec::new();
    let mut layers = Vec::new();
    let mut losses = Vec::new();
    let mut notes = Vec::new();
    let mut skipped = 0usize;
    let mut has_smil = false;
    let mut unsupported_tags: Vec<&str> = Vec::new();

    for (idx, item) in top_frags.iter().enumerate() {
        if item.skipped_invisible {
            continue;
        }
        let inline = inline_css(&item.body, &css_rules);
        for tok in ["<animate", "<animateTransform", "<animateMotion", "<set "] {
            if inline.contains(tok) {
                has_smil = true;
            }
        }
        for tok in ["<text", "<image", "<filter"] {
            if inline.contains(tok) {
                unsupported_tags.push(tok);
            }
        }
        let sub_svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{canvas_w}\" height=\"{canvas_h}\" viewBox=\"{viewbox_str}\">{defs_xml}{inline}</svg>"
        );
        match media_svg::rasterize_svg_rgba_sized(&sub_svg, canvas_w, canvas_h) {
            Ok(rgba) if rgba.len() == (canvas_w as usize) * (canvas_h as usize) * 4 => {
                let asset_id = format!("svg-asset-{idx}");
                let elem_id = format!("svg-elem-{idx}");
                let layer_id = format!("svg-layer-{idx}");
                assets.push(BitmapAsset { id: asset_id.clone(), width: canvas_w, height: canvas_h, rgba });
                elements.push(Element::Bitmap {
                    id: elem_id.clone(),
                    asset: asset_id,
                    x: 0.0,
                    y: 0.0,
                    width: canvas_w as f32,
                    height: canvas_h as f32,
                });
                layers.push(Layer { opacity_keys: Vec::new(), blend: "normal".to_owned(), order_keys: Vec::new(), tint: [1.0, 1.0, 1.0], tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
                    id: layer_id,
                    name: item.label.clone(),
                    order: layers.len() as i32,
                    frames: vec![Some(elem_id)],
                    transform: Transform::default(),
                    opacity: item.opacity,
                    tween: None,
                    mask: None,
                    mask_space: "layer".to_owned(),
                    mask_keys: Vec::new(),
                    binding: None,
                    visible: true,
                    deformers: Vec::new(),
                    secondary: false,
                    skin: None,
                });
            }
            Ok(_) => {
                if request.strict {
                    return Err(Open2dError::invalid_input(format!("SVG top-level element `{}` rasterized to unexpected buffer size (strict mode)", item.label)));
                }
                skipped += 1;
                add_loss(&mut losses, "svg-element-skipped", "SVG top-level element", &item.label, "Rasterized buffer size mismatch; layer skipped");
            }
            Err(e) => {
                if request.strict {
                    return Err(Open2dError::invalid_input(format!("SVG top-level element `{}` failed native media-svg rasterization: {e}", item.label)));
                }
                skipped += 1;
                add_loss(&mut losses, "svg-element-skipped", "SVG top-level element", &item.label, format!("Native media-svg rasterization failed: {e}"));
            }
        }
    }

    if layers.is_empty() {
        return Err(Open2dError::invalid_input("No SVG top-level elements could be rasterized into layers (refusing to return empty fake project)"));
    }

    if !unsupported_tags.is_empty() {
        unsupported_tags.sort();
        unsupported_tags.dedup();
        notes.push(format!("SVG contains elements outside media-svg full support ({unsupported_tags:?}); visual result reflects native media-svg subset"));
        add_loss(&mut losses, "svg-unsupported-feature", "SVG element subset", &main_name, format!("Unsupported/partial SVG elements encountered: {unsupported_tags:?}"));
    }
    if has_smil {
        add_loss(&mut losses, "svg-smil-unmapped", "SVG SMIL animation", &main_name, "SMIL <animate>/<set> tracks are not mapped to Open2D pose/tween timelines; static base pose imported");
    }
    if !css_rules.is_empty() {
        notes.push(format!("Inlined {} simple CSS selector rule(s) from <style> into element attributes before native rasterization", css_rules.len()));
    }
    notes.push(format!("Rasterized {} editable SVG layer(s) at {}x{} with Boost media-svg (`rasterize_svg_rgba_sized`), no external renderer", layers.len(), canvas_w, canvas_h));

    let mut achieved: Vec<&str> = vec!["F0"];
    if skipped == 0 && !has_smil {
        achieved.push("F1");
    } else {
        notes.push(format!("F1 static restoration not fully claimed: skipped_elements={skipped}, smil_present={has_smil}"));
    }
    achieved.push("F3");
    achieved.push("F4");
    let achieved_level = highest_level(&achieved);

    let layers_created = layers.len();
    let assets_created = assets.len();
    {
        let comp = &mut project.components[root_index];
        comp.elements = elements;
        comp.layers = layers;
    }
    project.assets = assets;
    verify_roundtrip(&project)?;

    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: "svg".to_owned(),
            format_version: "1.1".to_owned(),
            achieved_level,
            levels: levels_for(&achieved),
            losses,
            source_map: Default::default(),
            dependencies: Vec::new(),
            animations: Vec::new(),
            layers_created,
            parameters_created: 0,
            assets_created,
            verified_roundtrip: true,
            notes,
        },
    })
}

fn close_tag_of(_open_raw: &str) -> &'static str {
    "</g>"
}
