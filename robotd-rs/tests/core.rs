use robotd::{
    config::Config,
    drivers::{chassis_payload, decode_chassis},
    h7::{Packet, crc},
    pb,
    store::Store,
    validation,
};
use serde_json::json;

#[test]
fn protocol_crc_cobs_and_ranger_vectors() {
    assert_eq!(crc(b"123456789"), 0x29b1);
    for len in 0..=80 {
        for byte in [0, 255, 17] {
            let p = Packet {
                kind: 4,
                channel: 3,
                flags: 13,
                seq: 0xa100 + len,
                payload: vec![byte; len as usize],
            };
            let wire = p.encode();
            assert_eq!(Packet::decode(&wire[..wire.len() - 1]).unwrap(), p);
            let mut corrupt = wire.clone();
            corrupt[2] ^= 1;
            assert!(Packet::decode(&corrupt[..corrupt.len() - 1]).is_err());
        }
    }
    assert_eq!(
        chassis_payload(&pb::ChassisTarget {
            speed_m_s: 0.15,
            ..Default::default()
        }),
        [0, 150, 0, 0, 0, 0, 0, 0]
    );
    let (_, v) = decode_chassis(0x211, &[0, 1, 0, 240, 0, 0, 0, 128]).unwrap();
    assert_eq!(v["voltage_v"], 24.0);
    assert_eq!(v["fault_bits"], 128);
}

#[test]
fn chassis_and_neck_require_separate_can_channels_when_both_enabled() {
    let mut c = Config::defaults();
    c.chassis.channel = c.neck.channel;
    c.chassis.enabled = true;
    c.neck.enabled = false;
    c.validate().unwrap();
    c.neck.enabled = true;
    assert!(c.validate().is_err());
    c.chassis.enabled = false;
    c.validate().unwrap();
}

#[test]
fn config_validation_and_store_compare_and_swap() {
    let mut c = Config::defaults();
    c.left_arm.joints[1].id = 0;
    assert!(c.validate().is_err());
    c = Config::defaults();
    c.audio.prebuffer_ms = 1000;
    assert!(c.validate().is_err());
    c = Config::defaults();
    c.eyes.settings["jelly"]["frequency"] = json!(100);
    assert!(c.validate().is_err());
    let store = Store::open(":memory:", None).unwrap();
    let (rev, c) = store.config().unwrap();
    assert_eq!(rev, 1);
    assert_eq!(store.update(1, &c).unwrap(), 2);
    assert_eq!(
        store.update(1, &c).unwrap_err().code(),
        tonic::Code::Aborted
    );
    let t = pb::Targets {
        neck: Some(pb::NeckTarget {
            yaw_rad: Some(f64::NAN),
            pitch_rad: None,
        }),
        ..Default::default()
    };
    assert!(validation::targets(&t, &c).is_err());
}

#[test]
fn persisted_action_json_and_delete_revision() {
    let mut store = Store::open(":memory:", None).unwrap();
    // 旧版 Python 写入 snake_case 和枚举字符串，仍应按原协议读取。
    let a: pb::Action =
        serde_json::from_value(json!({"name":"test","duration_ms":500,"steps":[{"at_ms":0,
        "targets":{"chassis":{"mode":"ACKERMANN","speed_m_s":0.1,"ttl_ms":200}}}]}))
        .unwrap();
    validation::action(&a, &Config::defaults()).unwrap();
    assert_eq!(store.put(&a, 0).unwrap(), 1);
    assert_eq!(store.action("test").unwrap(), a);
    assert_eq!(store.delete("test", 1).unwrap(), 2);
    assert!(store.actions().unwrap().actions[0].deleted);
    assert!(store.put(&a, 0).is_err());
    assert_eq!(store.put(&a, 2).unwrap(), 3);
}

#[test]
fn manual_servo_is_individual_and_uses_fast_position_command() {
    use robotd::drivers::servo_position_command;
    let mut c = Config::defaults();
    c.left_arm.enabled = true;
    c.right_arm.enabled = false;
    let mut target = pb::Targets {
        servo: Some(pb::ServoTarget {
            right_arm: false,
            joint_index: 2,
            position_pwm: 904,
            restore_hold: false,
        }),
        ..Default::default()
    };
    validation::targets(&target, &c).unwrap();
    assert_eq!(
        servo_position_command(c.left_arm.joints[2].id, 904),
        "#002P0904T0001!"
    );
    target.servo.as_mut().unwrap().right_arm = true;
    assert!(validation::targets(&target, &c).is_err());
    target.servo.as_mut().unwrap().right_arm = false;
    target.servo.as_mut().unwrap().joint_index = 4;
    assert!(validation::targets(&target, &c).is_err());
    target.servo.as_mut().unwrap().joint_index = 0;
    target.servo.as_mut().unwrap().position_pwm = 499;
    assert!(validation::targets(&target, &c).is_err());
    target.servo.as_mut().unwrap().position_pwm = 2501;
    assert!(validation::targets(&target, &c).is_err());
}

#[test]
fn capture_uses_fresh_joint_angles_and_applies_step_duration() {
    let mut cfg = Config::defaults();
    cfg.left_arm.enabled = true;
    cfg.neck.enabled = true;
    cfg.neck.channel = 2;
    let mut snapshot = json!({"left_arm": {}, "waist": {
        "online": true, "joint_position_rad": -0.25, "feedback_time": 10.0
    }});
    for i in 0..4 {
        snapshot["left_arm"][i.to_string()] =
            json!({"position_rad": 0.1 * i as f64, "feedback_time": 10.0, "error": ""});
    }
    let request = pb::PresetCapture {
        name: "抬手".into(),
        left_arm: true,
        waist: true,
        move_ms: 500,
        ..Default::default()
    };
    assert!(robotd::actions::capture(&request, &snapshot, 13.0).is_err());
    let preset = robotd::actions::capture(&request, &snapshot, 11.0).unwrap();
    let sequence = pb::Action {
        name: "挥手".into(),
        definition: Some(pb::action::Definition::Sequence(pb::ActionSequence {
            motion_curve: pb::MotionCurve::ServoNative as i32,
            steps: vec![
                pb::PresetStep {
                    event: None,
                    preset: preset.name.clone(),
                    move_ms: Some(900),
                    hold_ms: 1100,
                    ..Default::default()
                },
                pb::PresetStep {
                    event: None,
                    preset: preset.name.clone(),
                    move_ms: None,
                    hold_ms: 250,
                    ..Default::default()
                },
            ],
            ..Default::default()
        })),
        ..Default::default()
    };
    let plan = robotd::actions::compile(&sequence, &cfg, |_| Ok(preset.clone())).unwrap();
    assert_eq!(plan.duration_ms, 2750);
    let waist = plan.steps[0].targets.as_ref().unwrap().waist.as_ref().unwrap();
    assert_eq!((waist.yaw_rad, waist.duration_ms), (-0.25, 900));
    let mut invalid = plan.steps[0].targets.clone().unwrap();
    invalid.waist.as_mut().unwrap().yaw_rad = 1.58;
    assert!(validation::targets(&invalid, &cfg).is_err());
    assert_eq!(plan.steps[1].at_ms, 2000);
    let arm = plan.steps[0]
        .targets
        .as_ref()
        .unwrap()
        .left_arm
        .as_ref()
        .unwrap();
    assert_eq!(arm.duration_ms, 900);
    assert!((arm.joint_rad[3] - 0.3).abs() < 1e-9);
}

#[test]
fn events_share_a_motion_boundary_and_can_finish_a_sequence() {
    let mut cfg = Config::defaults();
    cfg.audio.enabled = true;
    cfg.eyes.enabled = true;
    let action: pb::Action = serde_json::from_value(json!({"name":"问候","sequence":{"steps":[
        {"event":{"sound":"你好"}}, {"preset":"笑眼","move_ms":300},
        {"event":{"eye_expression":"HAPPY"},"hold_ms":50}, {"event":{"eye_expression":"NORMAL"}}
    ]}}))
    .unwrap();
    let pose: pb::Action = serde_json::from_value(
        json!({"name":"笑眼","preset":{"targets":{"eye_expression":"HAPPY"},"move_ms":500}}),
    )
    .unwrap();
    let plan = robotd::actions::compile(&action, &cfg, |_| Ok(pose.clone())).unwrap();
    assert_eq!(plan.duration_ms, 350);
    assert_eq!(
        plan.steps.iter().map(|s| s.at_ms).collect::<Vec<_>>(),
        [0, 0, 300, 350]
    );
    let bad: pb::Action = serde_json::from_value(json!({"name":"问候","sequence":{"steps":[
        {"event":{"sound":"你好"},"move_ms":20}
    ]}}))
    .unwrap();
    assert!(robotd::actions::compile(&bad, &cfg, |_| unreachable!()).is_err());

    // 音频禁用时仍可保存和编译含语音事件的序列（运行时自动跳过）。
    cfg.audio.enabled = false;
    assert!(robotd::actions::compile(&action, &cfg, |_| Ok(pose.clone())).is_ok());

    // 底盘目标 TTL 上限放宽至 2000 ms，以适应弱网遥控。
    cfg.chassis.enabled = true;
    let chassis_ok = pb::Targets {
        chassis: Some(pb::ChassisTarget {
            mode: pb::ChassisMode::Ackermann as i32,
            speed_m_s: 0.1,
            ttl_ms: 1500,
            ..Default::default()
        }),
        ..Default::default()
    };
    validation::targets(&chassis_ok, &cfg).unwrap();
    let mut chassis_bad = chassis_ok;
    chassis_bad.chassis.as_mut().unwrap().ttl_ms = 2001;
    assert!(validation::targets(&chassis_bad, &cfg).is_err());
}

#[test]
fn custom_curve_validation_and_step_override() {
    let mut cfg = Config::defaults();
    cfg.left_arm.enabled = true;
    let pose = pb::Action {
        name: "pose".into(),
        definition: Some(pb::action::Definition::Preset(pb::ActionPreset {
            move_ms: 500,
            targets: Some(pb::Targets {
                left_arm: Some(pb::ArmTarget {
                    joint_rad: vec![0.2, 0.0, 0.0, 0.0],
                    duration_ms: 500,
                }),
                ..Default::default()
            }),
        })),
        ..Default::default()
    };
    let valid_curve = json!({
        "keyframes": [
            { "t": 0.0, "v": 0.0, "in_t": 0.0, "in_v": 0.0, "out_t": 0.15, "out_v": 0.0 },
            { "t": 0.5, "v": 0.6, "in_t": 0.35, "in_v": 0.6, "out_t": 0.65, "out_v": 0.6 },
            { "t": 1.0, "v": 1.0, "in_t": 0.85, "in_v": 1.0, "out_t": 1.0, "out_v": 1.0 }
        ]
    });
    let seq: pb::Action = serde_json::from_value(json!({
        "name": "自定义测试",
        "sequence": {
            "motion_curve": "CUSTOM",
            "custom_curve": valid_curve,
            "steps": [
                { "preset": "pose" },
                { "preset": "pose", "motion_curve": "S_CURVE", "move_ms": 800 }
            ]
        }
    }))
    .unwrap();
    let plan = robotd::actions::compile(&seq, &cfg, |_| Ok(pose.clone())).unwrap();
    assert_eq!(plan.steps[0].motion_curve, pb::MotionCurve::Custom as i32);
    assert_eq!(plan.steps[0].custom_curve.as_ref().unwrap().keyframes.len(), 3);
    assert_eq!(plan.steps[1].motion_curve, pb::MotionCurve::SCurve as i32);
    assert!(plan.steps[1].custom_curve.is_none());

    // 校验各种非法曲线参数均应被拒绝。
    for bad_curve in [
        json!({"keyframes": [{"t": 0.0, "v": 0.0, "in_t": 0.0, "in_v": 0.0, "out_t": 0.1, "out_v": 0.1}]}),
        json!({"keyframes": [
            {"t": 0.1, "v": 0.0, "in_t": 0.1, "in_v": 0.0, "out_t": 0.2, "out_v": 0.1},
            {"t": 1.0, "v": 1.0, "in_t": 0.9, "in_v": 1.0, "out_t": 1.0, "out_v": 1.0}
        ]}),
        json!({"keyframes": [
            {"t": 0.0, "v": 0.0, "in_t": 0.0, "in_v": 0.0, "out_t": 0.2, "out_v": 1.2},
            {"t": 1.0, "v": 1.0, "in_t": 0.8, "in_v": 1.0, "out_t": 1.0, "out_v": 1.0}
        ]}),
        json!({"keyframes": [
            {"t": 0.0, "v": 0.0, "in_t": 0.0, "in_v": 0.0, "out_t": 0.7, "out_v": 0.2},
            {"t": 0.5, "v": 0.5, "in_t": 0.4, "in_v": 0.5, "out_t": 0.6, "out_v": 0.5},
            {"t": 1.0, "v": 1.0, "in_t": 0.8, "in_v": 1.0, "out_t": 1.0, "out_v": 1.0}
        ]}),
        json!({"keyframes": [
            {"t": 0.0, "v": 0.0, "in_t": 0.0, "in_v": 0.0, "out_t": 0.0, "out_v": 0.0},
            {"t": 0.005, "v": 0.3, "in_t": 0.002, "in_v": 0.3, "out_t": 0.5, "out_v": 0.3},
            {"t": 1.0, "v": 1.0, "in_t": 0.9, "in_v": 1.0, "out_t": 1.0, "out_v": 1.0}
        ]}),
    ] {
        let bad: pb::Action = serde_json::from_value(json!({
            "name": "bad",
            "sequence": { "motion_curve": "CUSTOM", "custom_curve": bad_curve, "steps": [{ "preset": "pose" }] }
        }))
        .unwrap();
        assert!(robotd::actions::compile(&bad, &cfg, |_| Ok(pose.clone())).is_err());
    }
}
