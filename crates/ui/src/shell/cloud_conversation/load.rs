//! How loaded a cloud computer is, from its last CPU, memory and disk sample:
//! the fractions the dithered load bars draw.
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::shell) struct MachineLoad {
    pub cpu: Option<f32>,
    pub memory: Option<f32>,
    pub disk: Option<f32>,
}

/// Each resource's fraction in use, `0..=1`; absent when not sampled.
pub(in crate::shell) fn machine_load(resources: &Value) -> MachineLoad {
    let used = |used: &str, total: &str| {
        let used = resources[used].as_f64()?;
        let total = resources[total].as_f64().filter(|total| *total > 0.0)?;
        Some((used / total).clamp(0.0, 1.0) as f32)
    };
    MachineLoad {
        cpu: resources["cpuPercent"]
            .as_f64()
            .map(|percent| (percent / 100.0).clamp(0.0, 1.0) as f32),
        memory: used("memoryUsedBytes", "memoryTotalBytes"),
        disk: used("diskUsedBytes", "diskTotalBytes"),
    }
}
