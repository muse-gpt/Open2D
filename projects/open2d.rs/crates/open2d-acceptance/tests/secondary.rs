//! Secondary motion acceptance: delayed/damped follower tracks, limits,
//! trusted checkpoints, per-layer opt-out and save/publish/runtime parity.

use std::collections::BTreeMap;

use open2d::runtime::RuntimeState;
use open2d::{
    BitmapAsset, BoneDef, ComponentDef, Element, EvalOverrides, Layer, LayerBinding, Project,
    ProjectCreateOptions, SecondaryCheckpoint, SecondaryDriver, SecondaryTrack, SkeletonDef,
    SkeletonPoseKey, Transform, evaluate_with,
};

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn track(id: &str, damping: f32, delay: f32) -> SecondaryTrack {
    SecondaryTrack {
        id: id.to_owned(),
        bone: "hair".to_owned(),
        driver: SecondaryDriver::ParentRotation,
        driver_bone: None,
        delay,
        damping,
        gain: 1.0,
        offset: 0.0,
        limits: Some([-100.0, 100.0]),
        enabled: true,
    }
}

fn bound_layer(id: &str, element: &str, secondary: bool) -> Layer {
    Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        frames: vec![Some(element.to_owned()); 24],
        binding: Some(LayerBinding::Bone {
            bone: "hair".to_owned(),
        }),
        secondary,
        ..Layer::default()
    }
}

fn secondary_project() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "secondary".to_owned(),
        width: 128,
        height: 128,
        fps: 24,
        duration_frames: 24,
        loops: false,
    })
    .expect("project");
    project.assets.push(BitmapAsset {
        id: "tex".to_owned(),
        width: 2,
        height: 2,
        rgba: vec![255; 16],
    });
    let mut locals = BTreeMap::new();
    locals.insert(
        "torso".to_owned(),
        Transform {
            x: 0.0,
            y: 0.0,
            rotation: 40.0,
            scale: 1.0,
        },
    );
    project.components.push(ComponentDef {
        id: "role".to_owned(),
        name: "Role".to_owned(),
        fps: 24,
        duration_frames: 24,
        skeleton: Some(SkeletonDef {
            bones: vec![
                BoneDef {
                    id: "torso".to_owned(),
                    parent: None,
                    rest: Transform::default(),
                    pivot: [0.0, 0.0],
                },
                BoneDef {
                    id: "hair".to_owned(),
                    parent: Some("torso".to_owned()),
                    rest: Transform {
                        x: 10.0,
                        y: 0.0,
                        rotation: 0.0,
                        scale: 1.0,
                    },
                    pivot: [0.0, 0.0],
                },
            ],
            attach_points: Vec::new(),
            pose_keys: vec![
                SkeletonPoseKey {
                    frame: 0,
                    name: None,
                    locals: BTreeMap::new(),
                },
                SkeletonPoseKey {
                    frame: 10,
                    name: None,
                    locals,
                },
            ],
            weights: None,
        }),
        layers: vec![
            bound_layer("follow", "px", true),
            bound_layer("base", "px", false),
        ],
        elements: vec![Element::Bitmap {
            id: "px".to_owned(),
            asset: "tex".to_owned(),
            x: 0.0,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        }],
        secondary: Vec::new(),
        ..ComponentDef::default()
    });
    project.components[0].secondary = vec![track("sway", 0.5, 0.0)];
    let mut root_layers = vec![
        bound_layer("root-follow", "px", true),
        bound_layer("root-base", "px", false),
    ];
    for layer in &mut root_layers {
        layer.frames = vec![Some("root-px".to_owned()); 24];
    }
    project.components[0].skeleton = project.components[1].skeleton.clone();
    project.components[0].layers = root_layers;
    project.components[0].elements = vec![Element::Bitmap {
        id: "root-px".to_owned(),
        asset: "tex".to_owned(),
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height: 2.0,
    }];
    project
}

fn sway_angle(project: &Project, frame: u32) -> f32 {
    let table = evaluate_with(project, frame, &EvalOverrides::default()).expect("evaluate");
    table
        .secondary
        .iter()
        .find(|entry| entry.id == "sway" && entry.instance == "stage")
        .expect("root track")
        .angle
}

#[test]
fn damping_delay_limits_and_fractional_interpolation_match_hand_computation() {
    let mut project = secondary_project();
    assert!(close(sway_angle(&project, 0), 0.0));
    assert!(
        close(sway_angle(&project, 9), 0.0),
        "pose key holds until frame 10"
    );
    assert!(
        close(sway_angle(&project, 10), 20.0),
        "0.5 * 0 + 0.5 * 40 = 20"
    );
    assert!(
        close(sway_angle(&project, 11), 30.0),
        "0.5 * 20 + 0.5 * 40 = 30"
    );

    // Fractional delay interpolates driver signals across the step at frame 10.
    project.components[0].secondary = vec![track("sway", 0.0, 1.5)];
    assert!(
        close(sway_angle(&project, 11), 20.0),
        "u = 9.5 between signals 0 and 40"
    );
    assert!(
        close(sway_angle(&project, 12), 40.0),
        "u = 10.5 between signals 40 and 40"
    );

    // Limits clamp the follower angle, not the reported target.
    let mut limited = track("sway", 0.0, 0.0);
    limited.limits = Some([-5.0, 12.0]);
    project.components[0].secondary = vec![limited];
    let table = evaluate_with(&project, 12, &EvalOverrides::default()).expect("evaluate");
    let resolved = table
        .secondary
        .iter()
        .find(|entry| entry.id == "sway")
        .expect("sway");
    assert!(close(resolved.target, 40.0) && close(resolved.angle, 12.0));

    // Disabling a layer's secondary switch keeps its binding on base skeleton.
    let follow = table
        .layers
        .iter()
        .find(|layer| layer.layer == "root-follow")
        .expect("follow layer");
    let base = table
        .layers
        .iter()
        .find(|layer| layer.layer == "root-base")
        .expect("base layer");
    assert!(
        follow.rotation - base.rotation > 10.0,
        "follow={} base={}",
        follow.rotation,
        base.rotation
    );

    // Cold jump to frame 13 equals sequential evaluation (pure simulation from 0).
    let jumped = sway_angle(&project, 13);
    let mut sequential = 0.0_f32;
    for frame in 0..=13 {
        sequential = sway_angle(&project, frame);
    }
    assert!(close(jumped, sequential));
}

#[test]
fn trusted_checkpoint_matches_cold_replay_and_future_checkpoint_is_ignored() {
    let project = secondary_project();
    let at10 = evaluate_with(&project, 10, &EvalOverrides::default()).expect("frame 10");
    let angle10 = at10
        .secondary
        .iter()
        .find(|entry| entry.id == "sway")
        .expect("sway")
        .angle;
    let mut angles = BTreeMap::new();
    angles.insert("sway".to_owned(), angle10);
    let checkpoint = SecondaryCheckpoint { frame: 10, angles };
    let mut overrides = EvalOverrides::default();
    overrides
        .secondary_checkpoints
        .insert("stage".to_owned(), checkpoint.clone());
    let resumed = evaluate_with(&project, 13, &overrides).expect("resumed");
    let cold = evaluate_with(&project, 13, &EvalOverrides::default()).expect("cold");
    let resumed_angle = resumed
        .secondary
        .iter()
        .find(|entry| entry.id == "sway")
        .expect("sway")
        .angle;
    let cold_angle = cold
        .secondary
        .iter()
        .find(|entry| entry.id == "sway")
        .expect("sway")
        .angle;
    assert!(
        close(resumed_angle, cold_angle),
        "resumed {resumed_angle} cold {cold_angle}"
    );

    let mut future = overrides.clone();
    future.secondary_checkpoints.insert(
        "stage".to_owned(),
        SecondaryCheckpoint {
            frame: 20,
            ..checkpoint
        },
    );
    let ignored = evaluate_with(&project, 13, &future).expect("future ignored");
    assert_eq!(ignored.secondary, cold.secondary);
}

#[test]
fn save_publish_and_runtime_round_trip_preserve_tracks() {
    let project = secondary_project();
    let json = project.save().expect("save");
    let reopened = Project::open(&json).expect("open");
    assert_eq!(
        reopened.components[0].secondary,
        project.components[0].secondary
    );

    let pkg = project.publish();
    assert!(
        pkg.required_capabilities
            .iter()
            .any(|cap| cap == "secondary")
    );
    let mut runtime = RuntimeState::from_package(&pkg).expect("runtime");
    runtime.seek(&pkg, 13.0).expect("seek");
    let runtime_table = runtime.evaluate(&pkg, 13).expect("runtime evaluate");
    let project_table =
        evaluate_with(&project, 13, &EvalOverrides::default()).expect("project evaluate");
    assert_eq!(runtime_table.secondary, project_table.secondary);
}

#[test]
fn invalid_secondary_tracks_are_rejected_atomically() {
    let project = secondary_project();
    let request = serde_json::json!({
        "cmd": "project.setSecondaryTracks",
        "project": project,
        "component": "stage",
        "tracks": [{
            "id": "bad", "bone": "hair", "delay": -1.0
        }],
        "baseRevision": project.revision,
    });
    assert!(open2d::execute(&request.to_string()).is_err());

    let self_drive = serde_json::json!({
        "cmd": "project.setSecondaryTracks",
        "project": project,
        "component": "stage",
        "tracks": [{
            "id": "bad", "bone": "hair", "driverBone": "hair", "damping": 0.5
        }],
        "baseRevision": project.revision,
    });
    assert!(open2d::execute(&self_drive.to_string()).is_err());
}
