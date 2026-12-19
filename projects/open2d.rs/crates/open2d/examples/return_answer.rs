//! Batch render the example without sending the illustration atlas across N-API every frame.
use open2d::{Project, RuntimePackage, evaluate, render_png};
use std::{env, error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(env::args().nth(1).expect("project directory"));
    let project = Project::open(&fs::read_to_string(out.join("project.json"))?)?;
    let report = project.validate_publish(&open2d::PublishOptions {
        start_frame: 0,
        end_frame: 192,
    })?;
    fs::write(
        out.join("publish-report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    let mut original = project.clone();
    for component in &mut original.components {
        for element in &mut component.elements {
            if let open2d::Element::Instance {
                wardrobe: Some(state),
                ..
            } = element
            {
                state.keys.clear();
            }
        }
    }
    fs::write(out.join("base-project.json"), original.save()?)?;
    let data = serde_json::to_string(&project.publish())?;
    fs::write(out.join("runtime-package.json"), &data)?;
    let player = RuntimePackage::open(&data)?;
    let key = [71, 72, 73, 136, 137, 152, 170];
    fs::create_dir_all(out.join("keyframes"))?;
    fs::create_dir_all(out.join("frames"))?;
    let mut frames = vec![];
    for i in 0..192 {
        frames.push(evaluate(&player, i)?);
    }
    let at = |f: usize, key: &str| frames[f].layers.iter().find(|l| l.key == key).unwrap();
    // The cuff overlaps the wrist, even as the camera pushes in and pulls back.
    for f in 137..192 {
        let hand = at(f, "hand-layer");
        let cuff = at(f, "slot:gloves");
        assert!((hand.x + 90.0 * hand.scale - cuff.x - 175.0 * cuff.scale).abs() < 0.01);
        assert!((hand.y + 167.0 * hand.scale - cuff.y).abs() < 0.01);
    }
    assert!(at(152, "slot:top").x > 250.0);
    assert_ne!(
        at(71, "face-0-0-0-0-layer").element,
        at(72, "face-0-0-0-0-layer").element
    );
    fs::write(out.join("frame-table.json"), serde_json::to_vec(&frames)?)?;
    for i in key {
        let bytes = render_png(&player, i)?;
        assert_eq!(bytes, render_png(&project, i)?);
        if matches!(i, 137 | 152) {
            let before = render_png(&original, i)?;
            assert_ne!(before, bytes, "wardrobe switch must be visible");
            fs::write(out.join(format!("contrast-{i}-base.png")), before)?;
            fs::write(out.join(format!("contrast-{i}-switched.png")), &bytes)?;
        }
        fs::write(out.join(format!("keyframes/frame-{i:03}.png")), bytes)?;
        println!("proof {i}");
    }
    if env::args().any(|s| s == "--proof") {
        return Ok(());
    }
    std::thread::scope(|scope| {
        for lane in 0..4 {
            let (player, out) = (&player, &out);
            scope.spawn(move || {
                for i in (lane..192).step_by(4) {
                    let file = format!("frame-{i:03}.png");
                    let bytes = if key.contains(&i) {
                        fs::read(out.join("keyframes").join(&file)).unwrap()
                    } else {
                        render_png(player, i).unwrap()
                    };
                    fs::write(out.join("frames").join(file), bytes).unwrap();
                    if i % 24 == 0 {
                        println!("frame {i}")
                    }
                }
            });
        }
    });
    Ok(())
}
