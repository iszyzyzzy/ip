use crate::{
    config::{Config, range},
    pb,
};
use anyhow::{Result, ensure};

pub fn targets(t: &pb::Targets, cfg: &Config) -> Result<()> {
    ensure!(
        t.chassis.is_some()
            || t.neck.is_some()
            || t.waist.is_some()
            || t.left_arm.is_some()
            || t.right_arm.is_some()
            || t.eyes.is_some()
            || t.blink.is_some()
            || t.servo.is_some()
            || t.eye_expression.is_some(),
        "目标不能为空"
    );
    if let Some(c) = &t.chassis {
        ensure!(cfg.chassis.enabled, "底盘已禁用");
        ensure!(
            (0..=3).contains(&c.mode) && (100..=2000).contains(&c.ttl_ms),
            "底盘模式或 TTL 无效"
        );
        range(
            c.speed_m_s,
            -cfg.chassis.max_speed_m_s,
            cfg.chassis.max_speed_m_s,
            "底盘速度",
        )?;
        range(
            c.yaw_rate_rad_s,
            -cfg.chassis.max_yaw_rate_rad_s,
            cfg.chassis.max_yaw_rate_rad_s,
            "自旋速度",
        )?;
        let limit = cfg
            .chassis
            .max_steering_rad
            .min(if c.mode == 0 { 0.698 } else { 1.571 });
        range(c.steering_rad, -limit, limit, "转角")?;
        ensure!(
            c.steering_rad.abs() <= 20f64.to_radians() || c.speed_m_s.abs() <= 0.525,
            "大转角速度超过 0.525 m/s"
        );
        ensure!(
            c.mode > 1 || c.yaw_rate_rad_s == 0.0,
            "阿克曼/斜移只接受速度和转角"
        );
        ensure!(
            c.mode < 2 || (c.speed_m_s == 0.0 && c.steering_rad == 0.0),
            "自旋/驻车不能指定速度和转角"
        );
        ensure!(c.mode != 3 || c.yaw_rate_rad_s == 0.0, "驻车模式不能运动");
    }
    if let Some(w) = &t.waist {
        let Some(cfg) = &cfg.waist else { anyhow::bail!("腰部未标定") };
        let Some(angle) = w.angle_rad else { anyhow::bail!("缺少腰部目标角度") };
        range(angle, cfg.axis.min_rad, cfg.axis.max_rad, "腰部角度")?;
        ensure!((1..=9999).contains(&w.duration_ms), "腰部运动时间无效");
        ensure!(t.chassis.is_none(), "腰部与底盘不能同时下发");
    }
    if let Some(n) = &t.neck {
        ensure!(cfg.neck.enabled, "颈部已禁用");
        ensure!(
            n.yaw_rad.is_some() || n.pitch_rad.is_some(),
            "颈部目标不能为空"
        );
        for (x, a) in [(n.yaw_rad, &cfg.neck.yaw), (n.pitch_rad, &cfg.neck.pitch)] {
            if let Some(x) = x {
                range(x, a.min_rad, a.max_rad, "颈部角度")?;
            }
        }
    }
    for (t, a) in [(&t.left_arm, &cfg.left_arm), (&t.right_arm, &cfg.right_arm)] {
        if let Some(t) = t {
            ensure!(a.enabled, "手臂已禁用");
            ensure!(
                t.joint_rad.len() == 4 && (1..=9999).contains(&t.duration_ms),
                "手臂需要 4 个关节角和有效时间"
            );
            for (x, j) in t.joint_rad.iter().zip(&a.joints) {
                range(*x, j.min_rad, j.max_rad, "关节目标")?;
            }
        }
    }
    if let Some(j) = &t.servo {
        ensure!(
            if j.right_arm {
                cfg.right_arm.enabled
            } else {
                cfg.left_arm.enabled
            },
            "手臂已禁用"
        );
        ensure!(
            j.joint_index < 4 && (500..=2500).contains(&j.position_pwm),
            "手动舵机编号或位置无效"
        );
        ensure!(
            t.left_arm.is_none() && t.right_arm.is_none(),
            "手动与整臂目标不能同时发送"
        );
    }
    if let Some(p) = &t.eyes {
        ensure!(cfg.eyes.enabled, "眼屏已禁用");
        for e in [&p.left, &p.right] {
            let e = e
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("必须同时提供左右眼"))?;
            range(e.gaze_x as f64, -1.0, 1.0, "gaze_x")?;
            range(e.gaze_y as f64, -1.0, 1.0, "gaze_y")?;
            range(e.openness as f64, 0.0, 1.4f32 as f64, "openness")?;
            range(e.brow as f64, -1.0, 1.0, "brow")?;
        }
        range(p.roll as f64, -0.8f32 as f64, 0.8f32 as f64, "roll")?;
    }
    if let Some(expression) = t.eye_expression {
        ensure!(cfg.eyes.enabled, "眼屏已禁用");
        ensure!(
            crate::eyes::v1::Expression::try_from(expression).is_ok(),
            "未知眼屏表情"
        );
    }
    if let Some(b) = &t.blink {
        ensure!(cfg.eyes.enabled, "眼屏已禁用");
        if let Some(d) = b.duration {
            range(d as f64, 0.08f32 as f64, 1.0, "眨眼时长")?;
        }
    }
    Ok(())
}
pub fn custom_curve(curve: &pb::CustomCurve) -> Result<()> {
    let kfs = &curve.keyframes;
    ensure!(
        (2..=16).contains(&kfs.len()),
        "自定义曲线关键帧数量须在 2～16 内"
    );
    for (i, k) in kfs.iter().enumerate() {
        for (name, val) in [
            ("t", k.t),
            ("v", k.v),
            ("in_t", k.in_t),
            ("in_v", k.in_v),
            ("out_t", k.out_t),
            ("out_v", k.out_v),
        ] {
            ensure!(val.is_finite(), "关键帧 {} 的 {} 必须有限", i + 1, name);
        }
        range(k.t, 0.0, 1.0, "关键帧时间")?;
        range(k.v, 0.0, 1.0, "关键帧进度")?;
        range(k.in_t, 0.0, 1.0, "入点时间手柄")?;
        range(k.in_v, 0.0, 1.0, "入点进度手柄")?;
        range(k.out_t, 0.0, 1.0, "出点时间手柄")?;
        range(k.out_v, 0.0, 1.0, "出点进度手柄")?;
    }
    let first = &kfs[0];
    let last = &kfs[kfs.len() - 1];
    ensure!(
        first.t.abs() <= 1e-6 && first.v.abs() <= 1e-6,
        "自定义曲线起点必须固定为 (0, 0)"
    );
    ensure!(
        (last.t - 1.0).abs() <= 1e-6 && (last.v - 1.0).abs() <= 1e-6,
        "自定义曲线终点必须固定为 (1, 1)"
    );
    for w in kfs.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        ensure!(b.t - a.t >= 0.01, "相邻关键帧时间间隔须至少 0.01");
        // 约束横向手柄落在相邻关键帧之间，保证时间函数单调非降、逆求解唯一。
        ensure!(
            a.out_t >= a.t - 1e-6 && a.out_t <= b.t + 1e-6,
            "出点时间手柄须落在相邻关键帧区间内"
        );
        ensure!(
            b.in_t >= a.t - 1e-6 && b.in_t <= b.t + 1e-6,
            "入点时间手柄须落在相邻关键帧区间内"
        );
    }
    Ok(())
}

pub fn motion_curve(curve_raw: i32, custom: Option<&pb::CustomCurve>) -> Result<pb::MotionCurve> {
    let curve = pb::MotionCurve::try_from(curve_raw)
        .map_err(|_| anyhow::anyhow!("未知的手臂运动曲线"))?;
    if curve == pb::MotionCurve::Custom {
        let c = custom.ok_or_else(|| anyhow::anyhow!("自定义曲线缺少关键帧"))?;
        custom_curve(c)?;
    } else if custom.is_some_and(|c| !c.keyframes.is_empty()) {
        anyhow::bail!("仅自定义曲线可携带关键帧");
    }
    Ok(curve)
}

pub fn action(a: &pb::Action, cfg: &Config) -> Result<()> {
    validate_plan(a, cfg, false)
}

pub fn sequence_plan(a: &pb::Action, cfg: &Config) -> Result<()> {
    validate_plan(a, cfg, true)
}

fn validate_plan(a: &pb::Action, cfg: &Config, sequence: bool) -> Result<()> {
    ensure!(
        !a.name.is_empty()
            && a.name.chars().count() <= 64
            && a.name
                .chars()
                .all(|x| x.is_alphanumeric() || x == '_' || x == '-'),
        "动作名称无效"
    );
    ensure!(
        a.duration_ms <= 600000 && (1..=1000).contains(&a.steps.len()),
        "动作时长或时间点数量无效"
    );
    let mut last = None;
    for s in &a.steps {
        ensure!(
            (s.at_ms < a.duration_ms
                || (sequence && s.event.is_some() && s.at_ms == a.duration_ms))
                && last.is_none_or(|x| s.at_ms > x || (sequence && s.at_ms == x)),
            "动作时间点必须递增且早于结束时间"
        );
        match (&s.targets, &s.event) {
            (Some(t), None) => {
                motion_curve(s.motion_curve, s.custom_curve.as_ref())?;
                targets(t, cfg)?;
            }
            (None, Some(event)) => {
                ensure!(
                    s.motion_curve == pb::MotionCurve::ServoNative as i32
                        && s.custom_curve.as_ref().is_none_or(|c| c.keyframes.is_empty()),
                    "事件步骤不能设置运动曲线"
                );
                match &event.kind {
                Some(pb::sequence_event::Kind::EyeExpression(e)) => targets(
                    &pb::Targets {
                        eye_expression: Some(*e),
                        ..Default::default()
                    },
                    cfg,
                )?,
                Some(pb::sequence_event::Kind::Sound(name)) => {
                    // 运行时语音失败会打日志并跳过，不因音频未启用阻断动作序列的保存与执行。
                    ensure!(
                        !name.is_empty() && !name.contains(['/', '\\', ':', '\0']),
                        "语音名须为音频文件的基本名称"
                    );
                }
                None => anyhow::bail!("缺少事件类型"),
            }
            }
            _ => anyhow::bail!("动作步骤须指定一个目标或事件"),
        }
        last = Some(s.at_ms);
    }
    Ok(())
}
