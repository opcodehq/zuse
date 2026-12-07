use super::*;
use async_trait::async_trait;
use std::sync::Mutex as StdMutex;
const UDID: &str = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
fn png() -> Vec<u8> {
    let mut bytes = vec![0; 33];
    bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    bytes[12..16].copy_from_slice(b"IHDR");
    bytes[16..20].copy_from_slice(&1080u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&1920u32.to_be_bytes());
    bytes
}
#[derive(Default)]
struct Fake {
    calls: StdMutex<Vec<(String, Vec<String>)>>,
    started: StdMutex<bool>,
    ios_booted: StdMutex<bool>,
    unavailable: StdMutex<Vec<String>>,
    avd_override: StdMutex<Option<String>>,
}
#[async_trait]
impl Runner for Fake {
    async fn run(&self, program: &str, args: &[String], _: Duration) -> Result<Vec<u8>> {
        self.calls
            .lock()
            .unwrap()
            .push((program.into(), args.into()));
        ensure!(
            !self
                .unavailable
                .lock()
                .unwrap()
                .iter()
                .any(|p| p == program),
            "Tool missing: {program}"
        );
        let args = args.iter().map(String::as_str).collect::<Vec<_>>();
        Ok(match args.as_slice() {
            ["-list-avds"] => b"Pixel_8\nFresh_AVD\n".to_vec(),
            ["devices"] => {
                if *self.started.lock().unwrap() {
                    b"List of devices attached\nemulator-5554\tdevice\nreal-phone\tdevice\n"
                        .to_vec()
                } else {
                    b"List of devices attached\nreal-phone\tdevice\n".to_vec()
                }
            }
            ["-s", "emulator-5554", "emu", "avd", "name"] => self
                .avd_override
                .lock()
                .unwrap()
                .as_ref()
                .map(|name| format!("{name}\nOK\n").into_bytes())
                .unwrap_or_else(|| b"Pixel_8\nOK\n".to_vec()),
            [
                "-s",
                "emulator-5554",
                "shell",
                "getprop",
                "sys.boot_completed",
            ] => b"1\n".to_vec(),
            ["-s", _, "exec-out", "screencap", "-p"]
            | ["simctl", "io", _, "screenshot", "--type=png", "-"] => png(),
            ["simctl", "list", "devices", "available", "--json"] => serde_json::to_vec(
                &serde_json::json!({"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-18-0":[{"udid":UDID,"name":"iPhone","isAvailable":true,"state":if *self.ios_booted.lock().unwrap() {"Booted"} else {"Shutdown"}}]}}),
            )?,
            ["simctl", "boot", _] => {
                *self.ios_booted.lock().unwrap() = true;
                vec![]
            }
            ["simctl", "getenv", _, "SIMULATOR_MAINSCREEN_SCALE"] => b"3.0\n".to_vec(),
            _ => vec![],
        })
    }
    async fn start(&self, program: &str, args: &[String]) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push((program.into(), args.into()));
        *self.started.lock().unwrap() = true;
        Ok(())
    }
}
fn controller(macos: bool) -> (Simulators, Arc<Fake>) {
    let fake = Arc::new(Fake::default());
    (
        Simulators::new(
            fake.clone(),
            Toolchain {
                macos,
                ..Toolchain::default()
            },
        ),
        fake,
    )
}
fn target(id: &str) -> Target {
    Target {
        chat_id: "chat".into(),
        device_id: id.into(),
    }
}
#[tokio::test]
async fn consent_sessions_and_cross_chat_shutdown_are_enforced() {
    let (sim, _) = controller(false);
    let t = target("android:Pixel_8");
    sim.configure("chat", true, false).await;
    assert!(sim.open(&t, true).await.is_err());
    sim.open(&t, false).await.unwrap();
    assert!(sim.screenshot(&t, true).await.is_err());
    let other = Target {
        chat_id: "other".into(),
        ..t.clone()
    };
    sim.configure("other", true, true).await;
    assert!(sim.screenshot(&other, true).await.is_err());
    sim.open(&other, true).await.unwrap();
    assert!(sim.close(&t, true, false).await.is_err());
    sim.close(&other, false, true).await.unwrap();
    sim.configure("chat", false, true).await;
    assert!(sim.screenshot(&t, false).await.is_err());
    assert!(!sim.state("chat").await.agent_access);
}
#[test]
fn malformed_catalogs_frames_and_inputs_are_rejected() {
    assert!(parse_ios(b"{}").is_err());
    assert!(png_size(b"bad").is_err());
    let mut huge = png();
    huge[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(png_size(&huge).is_err());
    for (x, y) in [
        (f64::NAN, 0.0),
        (0.0, f64::INFINITY),
        (-0.1, 0.0),
        (1.1, 0.0),
    ] {
        assert!(validate_input(&Input::Tap { x, y }).is_err());
    }
    assert!(
        validate_input(&Input::Text {
            text: "a".repeat(4097)
        })
        .is_err()
    );
    assert!(!emulator_serial("physical"));
    assert!(!valid_avd("-wipe-data"));
}
