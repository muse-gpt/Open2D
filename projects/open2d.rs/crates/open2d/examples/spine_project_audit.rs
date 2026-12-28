use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: spine_project_audit <dir>");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("spine")).collect();
    files.sort();
    let (mut total_bones, mut total_edges, mut total_missing, mut total_extra, mut total_unresolved, mut total_wrong, mut total_missing_parent, mut files_ok) = (0, 0, 0, 0, 0, 0, 0, 0);
    for sp in files {
        let json_path = sp.with_extension("json");
        if !json_path.exists() { println!("{}: no_json", sp.file_name().unwrap().to_string_lossy()); continue; }
        let meta = open2d::spine_project::inspect_spine_project(&std::fs::read(&sp).unwrap()).unwrap();
        let json: Value = serde_json::from_slice(&std::fs::read(&json_path).unwrap()).unwrap();
        let jbones = json["bones"].as_array().unwrap();
        let mut expected: HashMap<String, Option<String>> = HashMap::new();
        for b in jbones {
            let n = b["name"].as_str().unwrap().to_string();
            expected.insert(n, b.get("parent").and_then(|v| v.as_str()).map(|s| s.to_string()));
        }
        let names: Vec<String> = meta.bones.iter().map(|b| b.name.clone()).collect();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut dup = 0;
        for n in &names { if !seen.insert(n.as_str()) { dup += 1; } }
        let missing = expected.keys().filter(|k| !seen.contains(k.as_str())).count();
        let extra = names.iter().filter(|n| !expected.contains_key(n.as_str())).count();
        let mut unresolved = 0; let mut wrong = 0; let mut missing_parent = 0; let mut edges = 0;
        let mut first = None;
        if let Some(err) = &meta.bone_decode_error { println!("{}: decode_error={err}", sp.file_name().unwrap().to_string_lossy()); continue; }
        for (i, b) in meta.bones.iter().enumerate() {
            let Some(exp) = expected.get(&b.name) else { continue; };
            if exp.is_none() { if b.parent.is_some() || b.parent_ref.is_some() { wrong += 1; edges += 1; if first.is_none() { first = Some(format!("{}: root has parent", b.name)); } } continue; }
            edges += 1;
            if let Some(pidx) = b.parent {
                if pidx >= names.len() || Some(&names[pidx]) != exp.as_ref() { wrong += 1; if first.is_none() { first = Some(format!("{}: native={:?} expected={:?}", b.name, names.get(pidx), exp)); } }
            } else if b.parent_ref.is_some() { unresolved += 1; if first.is_none() { first = Some(format!("{}: unresolved ref {:?} expected={:?}", b.name, b.parent_ref, exp)); } }
            else { missing_parent += 1; if first.is_none() { first = Some(format!("{}: missing parent field expected={:?}", b.name, exp)); } }
        }
        total_bones += meta.bones.len(); total_edges += edges; total_missing += missing; total_extra += extra; total_unresolved += unresolved; total_wrong += wrong; total_missing_parent += missing_parent;
        if missing == 0 && extra == 0 && wrong == 0 && unresolved == 0 && missing_parent == 0 && dup == 0 { files_ok += 1; }
        println!("{}: bones={} json={} edges={} dup_names={} missing={} extra={} unresolved={} wrong={} missing_parent={} first={:?}", sp.file_name().unwrap().to_string_lossy(), meta.bones.len(), jbones.len(), edges, dup, missing, extra, unresolved, wrong, missing_parent, first);
    }
    println!("TOTAL files_ok={files_ok} bones={total_bones} edges={total_edges} missing={total_missing} extra={total_extra} unresolved={total_unresolved} wrong={total_wrong} missing_parent={total_missing_parent}");
}
