use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// A computer whose charger, permission and helper the test controls.
#[derive(Default)]
struct Fake {
    holds: Arc<AtomicUsize>,
    asked: AtomicUsize,
    battery: AtomicBool,
    refuses: AtomicBool,
    /// The system ended every hold given so far.
    lost: Arc<AtomicBool>,
}

struct FakeHold {
    holds: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
}

impl Held for FakeHold {
    fn active(&mut self) -> bool {
        !self.lost.load(Ordering::SeqCst)
    }
}

impl Drop for FakeHold {
    fn drop(&mut self) {
        self.holds.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Power for Fake {
    fn hold(&self) -> Result<Box<dyn Held>, Refused> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.refuses.load(Ordering::SeqCst) {
            return Err(Refused::NotAllowed);
        }
        self.lost.store(false, Ordering::SeqCst);
        self.holds.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeHold {
            holds: self.holds.clone(),
            lost: self.lost.clone(),
        }))
    }
    fn on_battery(&self) -> bool {
        self.battery.load(Ordering::SeqCst)
    }
}

struct Workspace {
    power: Arc<Fake>,
    at_work: watch::Sender<Vec<String>>,
    keep: KeepAwake,
    status: watch::Receiver<KeepAwakeStatus>,
}

impl Workspace {
    fn open(folder: &Path) -> Self {
        let power = Arc::new(Fake::default());
        let (at_work, chats) = watch::channel(Vec::new());
        let keep = KeepAwake::with_power(folder, chats, power.clone());
        let status = keep.status.clone();
        Self {
            power,
            at_work,
            keep,
            status,
        }
    }

    fn work(&self, chats: &[&str]) {
        self.at_work
            .send_replace(chats.iter().map(|chat| chat.to_string()).collect());
    }

    async fn until(&mut self, what: impl FnMut(&KeepAwakeStatus) -> bool) -> KeepAwakeStatus {
        tokio::time::timeout(Duration::from_secs(300), self.status.wait_for(what))
            .await
            .expect("the status never came")
            .unwrap()
            .clone()
    }

    fn holds(&self) -> usize {
        self.power.holds.load(Ordering::SeqCst)
    }

    fn asked(&self) -> usize {
        self.power.asked.load(Ordering::SeqCst)
    }
}

#[tokio::test(start_paused = true)]
async fn the_computer_is_held_exactly_while_chats_work() {
    let folder = tempfile::tempdir().unwrap();
    let mut here = Workspace::open(folder.path());
    here.work(&["a"]);
    here.until(|status| status.chats == ["a"]).await;
    assert_eq!(here.holds(), 1);
    // Another chat joins the same hold.
    here.work(&["a", "b"]);
    here.until(|status| status.chats == ["a", "b"]).await;
    assert_eq!((here.holds(), here.asked()), (1, 1));
    here.work(&[]);
    here.until(|status| !status.awake()).await;
    assert_eq!(here.holds(), 0);
}

#[tokio::test(start_paused = true)]
async fn by_default_work_on_battery_lets_the_computer_sleep() {
    let folder = tempfile::tempdir().unwrap();
    let mut here = Workspace::open(folder.path());
    here.power.battery.store(true, Ordering::SeqCst);
    here.work(&["a"]);
    let status = here.until(|status| status.on_battery).await;
    assert!(!status.awake());
    assert_eq!(here.asked(), 0);
    // The charger goes in, and out again, while the agent works.
    here.power.battery.store(false, Ordering::SeqCst);
    here.until(|status| status.awake() && !status.on_battery)
        .await;
    here.power.battery.store(true, Ordering::SeqCst);
    here.until(|status| !status.awake() && status.on_battery)
        .await;
    assert_eq!(here.holds(), 0);
    here.keep.choose(KeepAwakeWhen::Always).unwrap();
    let status = here.until(KeepAwakeStatus::awake).await;
    assert!(!status.on_battery);
}

#[tokio::test(start_paused = true)]
async fn never_lets_go_at_once_and_is_remembered() {
    let folder = tempfile::tempdir().unwrap();
    let mut here = Workspace::open(folder.path());
    here.work(&["a"]);
    here.until(KeepAwakeStatus::awake).await;
    let answer = here.keep.choose(KeepAwakeWhen::Never).unwrap();
    assert_eq!(answer.when, KeepAwakeWhen::Never);
    here.until(|status| !status.awake()).await;
    assert_eq!(here.holds(), 0);
    drop(here);
    tokio::time::sleep(Duration::from_secs(1)).await;

    let again = Workspace::open(folder.path());
    assert_eq!(again.status.borrow().when, KeepAwakeWhen::Never);
}

#[tokio::test(start_paused = true)]
async fn a_damaged_file_means_the_default() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("keep-awake.json"), "{\"when\":").unwrap();
    let here = Workspace::open(folder.path());
    assert_eq!(here.status.borrow().when, KeepAwakeWhen::PluggedIn);
}

#[tokio::test(start_paused = true)]
async fn a_computer_that_refuses_says_so_before_any_work() {
    let folder = tempfile::tempdir().unwrap();
    let mut here = Workspace::open(folder.path());
    here.power.refuses.store(true, Ordering::SeqCst);
    let _asking = here.keep.watch();
    let refused =
        |status: &KeepAwakeStatus| status.unavailable == Some(KeepAwakeUnavailable::NoLoginSession);
    here.until(refused).await;
    // It is not asked over and over while the same work goes on.
    here.work(&["a"]);
    tokio::time::sleep(RECHECK * 5).await;
    assert_eq!(here.asked(), 2);
    assert!(!here.status.borrow().awake());
    // Later work finds that it is allowed after all.
    here.work(&[]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    here.power.refuses.store(false, Ordering::SeqCst);
    here.work(&["b"]);
    here.until(|status| status.awake() && status.unavailable.is_none())
        .await;
}

#[tokio::test(start_paused = true)]
async fn asking_whether_it_works_leaves_nothing_held() {
    let folder = tempfile::tempdir().unwrap();
    let here = Workspace::open(folder.path());
    let _asking = here.keep.watch();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!((here.asked(), here.holds()), (1, 0));
}

#[tokio::test(start_paused = true)]
async fn a_hold_the_system_ended_is_taken_again() {
    let folder = tempfile::tempdir().unwrap();
    let mut here = Workspace::open(folder.path());
    here.work(&["a"]);
    here.until(KeepAwakeStatus::awake).await;
    here.power.lost.store(true, Ordering::SeqCst);
    tokio::time::sleep(RECHECK * 2).await;
    assert_eq!((here.asked(), here.holds()), (2, 1));
}

#[tokio::test(start_paused = true)]
async fn stopping_lets_the_computer_sleep() {
    let folder = tempfile::tempdir().unwrap();
    let mut here = Workspace::open(folder.path());
    here.work(&["a"]);
    here.until(KeepAwakeStatus::awake).await;
    here.keep.stop();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(here.holds(), 0);
}

#[tokio::test(start_paused = true)]
async fn workspaces_of_one_computer_share_the_choice_and_name_only_their_own_chats() {
    let folder = tempfile::tempdir().unwrap();
    let mut here = Workspace::open(folder.path());
    let mut there = Workspace::open(folder.path());
    there.work(&["private"]);
    let status = here.until(|status| status.elsewhere).await;
    assert!(status.awake() && status.chats.is_empty());
    here.keep.choose(KeepAwakeWhen::Never).unwrap();
    there
        .until(|status| status.when == KeepAwakeWhen::Never && !status.awake())
        .await;
    here.until(|status| !status.awake()).await;
    assert_eq!(there.holds(), 0);
}
