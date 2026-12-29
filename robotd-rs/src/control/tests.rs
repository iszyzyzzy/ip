use super::*;
use anyhow::{Result, anyhow};
use serde_json::Value;

struct FaultyDevices {
    emergency: Arc<AtomicBool>,
    fail_apply: Arc<AtomicBool>,
}

impl Devices for FaultyDevices {
    fn chassis_estop(&self) -> bool { self.emergency.load(Ordering::SeqCst) }
    fn clear_chassis_estop(&mut self) -> Result<()> { Ok(()) }
    fn parked_after_reset(&self) -> bool { !self.chassis_estop() }
    fn begin(&mut self) -> Result<()> {
        Ok(())
    }
    fn apply(&mut self, _: &pb::Targets) -> Result<()> {
        if self.fail_apply.load(Ordering::SeqCst) {
            return Err(anyhow!("模拟串口断开"));
        }
        Ok(())
    }
    fn teach(&mut self, _: usize, _: bool) -> Result<()> {
        Ok(())
    }
    fn configure_eyes(&mut self, _: &Value, _: bool) -> Result<()> {
        Ok(())
    }
    fn release_control(&mut self) -> Result<()> { Ok(()) }
    fn stop(&mut self) -> Result<()> {
        Ok(())
    }
    fn stop_chassis(&mut self) -> Result<()> {
        Ok(())
    }
    fn zero(&mut self, _: u8) -> Result<()> {
        Ok(())
    }
    fn chassis(&mut self, _: &pb::ChassisTarget) -> Result<()> {
        Ok(())
    }
    fn poll(&mut self) -> Result<()> {
        Ok(())
    }
    fn snapshot(&self) -> Value {
        serde_json::json!({})
    }
}

fn expect_err(result: Result<Reply, Status>) -> Status {
    match result {
        Ok(_) => panic!("预期返回错误"),
        Err(status) => status,
    }
}

fn new_test_engine() -> Engine {
    let mut e = Engine::new(
        Store::open(":memory:", None).unwrap(),
        true,
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    e.reconnect();
    e
}

#[tokio::test]
async fn arm_action_finishes_without_disabling_head_or_stopping_servos() {
    let mut e = new_test_engine();
    let action: pb::Action = serde_json::from_value(serde_json::json!({
        "name":"保持", "duration_ms":200, "steps":[{"at_ms":0,
        "targets":{"left_arm":{"joint_rad":[0.0,0.0,0.0,0.0],"duration_ms":100}}}]
    })).unwrap();
    e.store.put(&action, 0).unwrap();
    let Reply::Lease(l) = e.process(Op::Acquire(pb::AcquireRequest {
        owner:"测试".into(), ttl_ms:1000, clear_latch:false,
    })).unwrap() else { panic!("缺少控制租约") };
    let idle_stops = |e: &Engine| e.devices.as_ref().unwrap().snapshot()["events"]
        .as_array().unwrap().iter().filter(|v| v["operation"] == "stop").count();
    let before = idle_stops(&e);
    e.process(Op::Run(pb::RunRequest {token:l.token, name:action.name})).unwrap();
    e.tick();
    e.action.as_mut().unwrap().start = Instant::now() - Duration::from_millis(201);
    e.tick();
    assert!(e.action.is_none());
    assert_eq!(idle_stops(&e), before);
    e.stop_motion(true);
    assert_eq!(idle_stops(&e), before+1);
}

#[tokio::test]
async fn release_and_expiry_park_without_disabling_neck() {
    let mut e = new_test_engine();
    for expired in [false, true] {
        let Reply::Lease(l) = e.process(Op::Acquire(pb::AcquireRequest {
            owner: "测试".into(), ttl_ms: 1000, clear_latch: false,
        })).unwrap() else { panic!("缺少租约") };
        if expired {
            e.lease_end = Instant::now();
            e.tick();
        } else {
            e.process(Op::Release(pb::LeaseRequest { token: l.token })).unwrap();
        }
        assert!(e.lease.is_none() && !e.latched);
        let snapshot = e.devices.as_ref().unwrap().snapshot();
        let event = snapshot["events"].as_array().unwrap().last().unwrap();
        assert_eq!(event["operation"], "chassis");
        assert_eq!(event["value"]["mode"], pb::ChassisMode::Park as i32);
    }
    e.process(Op::Stop(pb::StopRequest { latch: true })).unwrap();
    assert!(e.latched);
    assert_eq!(e.devices.as_ref().unwrap().snapshot()["events"].as_array().unwrap().last().unwrap()["operation"], "stop");
}

#[tokio::test]
async fn hardware_stop_requires_manual_clear_and_new_feedback() {
    let mut e = new_test_engine();
    let emergency = Arc::new(AtomicBool::new(false));
    e.devices = Some(Box::new(FaultyDevices {
        emergency: emergency.clone(), fail_apply: Default::default(),
    }));
    let mut r = pb::AcquireRequest { owner: "测试".into(), ttl_ms: 1000, clear_latch: false };
    e.process(Op::Acquire(r.clone())).unwrap();
    emergency.store(true, Ordering::SeqCst);
    e.next_poll = Instant::now();
    e.tick();
    assert!(e.latched && e.lease.is_none());
    assert!(e.process(Op::Acquire(r.clone())).is_err());
    r.clear_latch = true;
    let Reply::Clearing(rev) = e.process(Op::Acquire(r.clone())).unwrap() else { panic!() };
    assert!(e.process(Op::FinishUnlock(r.clone(), rev)).is_err());
    emergency.store(false, Ordering::SeqCst);
    e.process(Op::Stop(pb::StopRequest { latch: true })).unwrap();
    assert!(e.process(Op::FinishUnlock(r.clone(), rev)).is_err());
    emergency.store(true, Ordering::SeqCst);
    let Reply::Clearing(rev) = e.process(Op::Acquire(r.clone())).unwrap() else { panic!() };
    emergency.store(false, Ordering::SeqCst);
    assert!(matches!(e.process(Op::FinishUnlock(r, rev)), Ok(Reply::Lease(_))));
    assert!(e.stopped && e.chassis.is_none());
}

#[tokio::test]
async fn clear_latch_recovers_after_io_fault() {
    let mut e = new_test_engine();
    let fail = Arc::new(AtomicBool::new(true));
    e.devices = Some(Box::new(FaultyDevices {
        fail_apply: fail.clone(),
        emergency: Default::default(),
    }));

    let Reply::Lease(lease) = e
        .process(Op::Acquire(pb::AcquireRequest {
            owner: "tester".into(),
            ttl_ms: 1000,
            clear_latch: false,
        }))
        .unwrap()
    else {
        panic!("缺少租约");
    };
    assert_eq!(lease.token.len(), 32);

    let err = expect_err(e.process(Op::Targets(pb::TargetRequest {
        token: lease.token,
        teaching: None,
        targets: Some(pb::Targets {
            neck: Some(pb::NeckTarget {
                yaw_rad: Some(0.1),
                pitch_rad: None,
            }),
            ..Default::default()
        }),
    })));
    assert_eq!(err.code(), tonic::Code::Unavailable);
    assert!(e.latched);
    assert!(e.devices.is_none());
    assert!(!e.fault.is_empty());
    assert_eq!(e.applied, 0);

    let denied = expect_err(e.process(Op::Acquire(pb::AcquireRequest {
        owner: "tester".into(),
        ttl_ms: 1000,
        clear_latch: false,
    })));
    assert_eq!(denied.code(), tonic::Code::FailedPrecondition);

    let Reply::Lease(recovered) = e
        .process(Op::Acquire(pb::AcquireRequest {
            owner: "tester".into(),
            ttl_ms: 1000,
            clear_latch: true,
        }))
        .unwrap()
    else {
        panic!("clear_latch 应重建设备并恢复租约");
    };
    assert_eq!(recovered.token.len(), 32);
    assert!(!e.latched);
    assert!(e.fault.is_empty());
    assert_eq!(e.applied, e.config_revision);
    assert!(e.devices.is_some());
}

#[tokio::test]
async fn config_update_is_not_blocked_by_existing_actions() {
    let mut e = new_test_engine();
    let mut cfg = e.cfg.clone();
    cfg.left_arm.enabled = true;
    e.process(Op::Update(pb::ConfigUpdate {
        expected_revision: e.config_revision,
        config: Some(crate::to_struct(&cfg.value())),
    }))
    .unwrap();

    let action = pb::Action {
        name: "抬臂".into(),
        duration_ms: 300,
        steps: vec![pb::ActionStep {
            event: None,
            at_ms: 0,
            targets: Some(pb::Targets {
                left_arm: Some(pb::ArmTarget {
                    joint_rad: vec![0.4, 0.0, 0.0, 0.0],
                    duration_ms: 200,
                }),
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    e.process(Op::Put(pb::ActionUpdate {
        expected_revision: 0,
        action: Some(action),
    }))
    .unwrap();

    // 收窄关节限位后并禁用左臂，历史动作库不应阻止配置更新。
    cfg.left_arm.joints[0].min_rad = -0.2;
    cfg.left_arm.joints[0].max_rad = 0.2;
    cfg.left_arm.enabled = false;
    e.process(Op::Update(pb::ConfigUpdate {
        expected_revision: e.config_revision,
        config: Some(crate::to_struct(&cfg.value())),
    }))
    .unwrap();

    let Reply::Lease(lease) = e
        .process(Op::Acquire(pb::AcquireRequest {
            owner: "tester".into(),
            ttl_ms: 1000,
            clear_latch: false,
        }))
        .unwrap()
    else {
        panic!("缺少租约");
    };
    // 真正运行动作时仍应拦截与当前配置不兼容的动作。
    let run_err = expect_err(e.process(Op::Run(pb::RunRequest {
        token: lease.token,
        name: "抬臂".into(),
    })));
    assert_eq!(run_err.code(), tonic::Code::InvalidArgument);
}

#[tokio::test]
async fn action_step_delay_does_not_latch_or_drop_devices() {
    let mut e = new_test_engine();
    e.action = Some(ActiveAction {
        plan: pb::Action {
            name: "点头".into(),
            duration_ms: 1000,
            steps: vec![pb::ActionStep {
                event: None,
                at_ms: 0,
                targets: Some(pb::Targets {
                    neck: Some(pb::NeckTarget {
                        yaw_rad: Some(0.1),
                        pitch_rad: None,
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        },
        start: Instant::now() - Duration::from_millis(500),
        next: 0,
        relative: false,
        previous: Default::default(),
        segment: None,
    });

    e.tick();
    assert!(e.fault.is_empty());
    assert!(!e.latched);
    assert!(e.devices.is_some());
    assert!(!e.stopped);
    assert_eq!(e.action.as_ref().unwrap().next, 1);
}
#[test]
fn arm_curve_samples_between_known_poses_and_lands_after_a_late_tick() {
    let pose = |value| pb::Targets {
        left_arm: Some(pb::ArmTarget {
            joint_rad: vec![value; 4],
            duration_ms: 400,
        }),
        ..Default::default()
    };
    for (curve, quarter) in [
        (ResolvedCurve::SCurve, 0.15625),
        (ResolvedCurve::SCurveStrong, 0.070556640625),
    ] {
        let mut previous = pb::Targets::default();
        assert!(ArmSegment::begin(&mut previous, &pose(0.0), 0, curve.clone()).is_none());
        let mut segment = ArmSegment::begin(&mut previous, &pose(1.0), 400, curve).unwrap();
        let mut sample = pb::Targets::default();
        segment.sample(60, &mut sample);
        assert_eq!(
            sample.left_arm.as_ref().unwrap().joint_rad,
            vec![quarter; 4]
        );
        segment.sample(420, &mut sample);
        assert_eq!(
            sample.left_arm.unwrap(),
            pb::ArmTarget {
                joint_rad: vec![1.0; 4],
                duration_ms: 1
            }
        );
        assert!(sample.right_arm.is_none());
    }
}

#[test]
fn custom_curve_samples_bezier_keyframes_and_native_to_custom_transition() {
    let pose = |value| pb::Targets {
        left_arm: Some(pb::ArmTarget {
            joint_rad: vec![value; 4],
            duration_ms: 400,
        }),
        ..Default::default()
    };
    let keyframes = vec![
        pb::CurveKeyframe {
            t: 0.0,
            v: 0.0,
            in_t: 0.0,
            in_v: 0.0,
            out_t: 0.25,
            out_v: 0.25,
        },
        pb::CurveKeyframe {
            t: 0.5,
            v: 0.8,
            in_t: 0.25,
            in_v: 0.8,
            out_t: 0.75,
            out_v: 0.8,
        },
        pb::CurveKeyframe {
            t: 1.0,
            v: 1.0,
            in_t: 0.75,
            in_v: 1.0,
            out_t: 1.0,
            out_v: 1.0,
        },
    ];
    // 第 1 步先用 ServoNative 到位 0.0，第 2 步切到 Custom 应能拿到起点 0.0 并完成曲线插值。
    let mut previous = pb::Targets::default();
    assert!(ArmSegment::begin(&mut previous, &pose(0.0), 0, ResolvedCurve::ServoNative).is_none());
    let mut segment = ArmSegment::begin(
        &mut previous,
        &pose(1.0),
        400,
        ResolvedCurve::Custom(keyframes),
    )
    .unwrap();
    let mut sample = pb::Targets::default();
    // elapsed=160 -> end=200 -> t=0.5，正好落在中间关键帧 v=0.8。
    segment.sample(160, &mut sample);
    let q = sample.left_arm.as_ref().unwrap().joint_rad[0];
    assert!((q - 0.8).abs() < 1e-6, "预期 t=0.5 时权重 0.8，实际 {q}");
    // elapsed=60 -> end=100 -> t=0.25，进度应严格介于 0 与 0.8 之间。
    segment.sample(60, &mut sample);
    let q_early = sample.left_arm.as_ref().unwrap().joint_rad[0];
    assert!(q_early > 0.0 && q_early < 0.8);
    // 尾步精准落位到 1.0。
    segment.sample(420, &mut sample);
    assert_eq!(sample.left_arm.unwrap().joint_rad, vec![1.0; 4]);
}

#[tokio::test]
async fn acquire_allows_extended_lease_ttl_up_to_15000ms() {
    let mut e = new_test_engine();
    let err = expect_err(e.process(Op::Acquire(pb::AcquireRequest {
        owner: "tester".into(),
        ttl_ms: 15001,
        clear_latch: false,
    })));
    assert_eq!(err.code(), tonic::Code::InvalidArgument);

    let Reply::Lease(lease) = e
        .process(Op::Acquire(pb::AcquireRequest {
            owner: "tester".into(),
            ttl_ms: 15000,
            clear_latch: false,
        }))
        .unwrap()
    else {
        panic!("应允许 15000 ms 租约");
    };
    assert_eq!(lease.ttl_ms, 15000);
}

#[tokio::test]
async fn hub_snapshot_includes_simulated_network_status() {
    let hub = Hub::start(
        Store::open(":memory:", None).unwrap(),
        true,
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let net = hub.snapshot().network.expect("应携带网络状态");
    assert_eq!(net.kind, "wifi");
    assert!(net.connected);
    assert_eq!(net.signal_percent, Some(85));
    assert_eq!(net.rssi_dbm, Some(-55));
    assert!(net.updated_at_ms > 0);
    hub.shutdown().await;
}

#[tokio::test]
async fn teaching_blocks_motion_until_explicit_hold() {
    let mut e = new_test_engine();
    e.cfg.left_arm.enabled = true;
    let Reply::Lease(lease) = e.process(Op::Acquire(pb::AcquireRequest {
        owner: "示教测试".into(), ttl_ms: 3000, clear_latch: false,
    })).unwrap() else { panic!("缺少租约") };
    let teach = |free| Op::Targets(pb::TargetRequest {
        token: lease.token.clone(), targets: None,
        teaching: Some(pb::ArmTeaching { right_arm: false, free }),
    });
    let motion = || Op::Targets(pb::TargetRequest {
        token: lease.token.clone(), teaching: None,
        targets: Some(pb::Targets {
            left_arm: Some(pb::ArmTarget { joint_rad: vec![0.0; 4], duration_ms: 60 }),
            ..Default::default()
        }),
    });
    e.process(teach(true)).unwrap();
    assert_eq!(e.teaching_mask, 1);
    assert_eq!(expect_err(e.process(motion())).code(), tonic::Code::FailedPrecondition);
    e.process(teach(false)).unwrap();
    e.process(motion()).unwrap();
}

#[tokio::test]
async fn waist_capture_and_sequence_use_position_and_step_time() {
    let mut e = new_test_engine();
    let mut cfg = e.cfg.value();
    let mut req = pb::TargetRequest {
        targets: Some(pb::Targets {
            waist: Some(pb::WaistTarget { yaw_rad: 0.25, duration_ms: 100 }),
            ..Default::default()
        }),
        ..Default::default()
    };
    // 实车从独立标定文件恢复中心，不要求配置库有腰部条目。
    assert!(validation::targets(req.targets.as_ref().unwrap(), &e.cfg).is_ok());

    let mit = serde_json::json!({"pmax":12.5, "vmax":10, "tmax":28});
    cfg["neck"]["pitch_mit"] = mit.clone();
    cfg["neck"]["pitch"]["tuning"]["max_velocity"] = 1.into();
    cfg["waist"] = serde_json::json!({"axis":cfg["neck"]["pitch"], "mit":mit});
    e.cfg = Config::parse(cfg).unwrap();
    e.reconnect();
    let Reply::Lease(l) = e.process(Op::Acquire(pb::AcquireRequest {
        owner: "腰部测试".into(), ttl_ms: 3000, clear_latch: false,
    })).unwrap() else { panic!("缺少控制租约") };
    req.token = l.token.clone();
    e.teaching_mask = 1;
    assert_eq!(expect_err(e.process(Op::Targets(req.clone()))).code(), tonic::Code::FailedPrecondition);
    e.teaching_mask = 0;
    e.process(Op::Targets(req.clone())).unwrap();
    let capture = pb::PresetCapture {
        name: "转身".into(), waist: true, move_ms: 400, ..Default::default()
    };
    let stale = serde_json::json!({"waist":{"joint_position_rad":0.25,"feedback_time":8,
        "feedback_age_ms":101,"fault":"无"}});
    assert!(crate::actions::capture(&capture, &stale, 8.1).is_err());
    e.process(Op::Capture(capture)).unwrap();
    req.targets.as_mut().unwrap().waist.as_mut().unwrap().yaw_rad = 0.0;
    e.process(Op::Targets(req.clone())).unwrap();
    req.targets.as_mut().unwrap().waist.as_mut().unwrap().yaw_rad = 1.7;
    assert!(e.process(Op::Targets(req)).is_err());

    let action = serde_json::from_value(serde_json::json!({
        "name":"迎宾","sequence":{"steps":[{"preset":"转身","move_ms":800}]}
    })).unwrap();
    e.put_action(action, 0).unwrap();
    e.process(Op::Run(pb::RunRequest {token:l.token, name:"迎宾".into()})).unwrap();
    e.tick();
    let state = e.devices.as_ref().unwrap().snapshot();
    assert_eq!(state["waist"]["joint_position_rad"], 0.25);
    let last = state["events"].as_array().unwrap().last().unwrap();
    let targets: pb::Targets = serde_json::from_value(last["value"].clone()).unwrap();
    assert_eq!(targets.waist.unwrap().duration_ms, 800);
}
