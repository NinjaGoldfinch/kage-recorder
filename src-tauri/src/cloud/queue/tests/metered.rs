//! A metered connection as the queue meets it: the probe answers, the queue
//! waits or carries on by the stored choice, and a change is noticed by the
//! event, by the minute's re-read, or by the policy being stored again.

use super::*;
use crate::cloud::auto::{CloudPolicy, MeteredChoice};
use crate::lcu::GameflowPhase::Lobby;

impl Env {
    fn set_metered(&self, metered: bool) {
        self.metered.store(metered, Ordering::SeqCst);
    }

    /// Stores the choice and tells the queue, as `cloud_set_policy` does.
    fn choose(&self, on_metered: MeteredChoice) {
        self.db
            .set_cloud_policy(&CloudPolicy {
                metered: on_metered,
                ..CloudPolicy::default()
            })
            .unwrap();
        self.handle.policy_changed();
    }
}

#[tokio::test]
async fn a_metered_connection_holds_the_row_until_it_is_not_metered() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.set_metered(true);
        env.enqueue().await;
        env.phase(Lobby);
        let list = env.barrier().await;
        assert_eq!(list[0].waiting, Some(UploadWait::Metered));
        assert_eq!(env.requests_but_sync(), 0);
        // What the window reads.
        assert_eq!(
            serde_json::to_value(list[0].waiting.as_ref().unwrap()).unwrap(),
            json!({ "kind": "metered" })
        );

        env.set_metered(false);
        env.handle.network_changed();
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn the_upload_choice_goes_on_a_metered_connection() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.choose(MeteredChoice::Upload);
        env.set_metered(true);
        env.enqueue().await;
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn a_connection_that_becomes_metered_pauses_an_upload_in_flight() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.stalled(2).await;
        env.set_metered(true);
        env.handle.network_changed();
        env.until_state(env.id, UploadState::Paused).await;
        // The paused row says why, so the window does not call it a pause the
        // person made.
        env.until_waiting(UploadWait::Metered).await;

        env.tweak(|k| k.stall_all = false);
        env.set_metered(false);
        env.handle.network_changed();
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn choosing_to_pause_stops_an_upload_that_was_going_on_a_metered_connection() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.choose(MeteredChoice::Upload);
        env.set_metered(true);
        env.stalled(2).await;
        env.choose(MeteredChoice::Pause);
        env.until_state(env.id, UploadState::Paused).await;

        env.tweak(|k| k.stall_all = false);
        env.choose(MeteredChoice::Upload);
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn a_missed_event_is_caught_by_the_re_read() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        env.timing.metered_every = Duration::from_millis(50);
        env.restart().await;
        env.set_metered(true);
        env.enqueue().await;
        env.phase(Lobby);
        env.until_waiting(UploadWait::Metered).await;

        // No event: the queue asks again by itself while a row is live.
        env.set_metered(false);
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}
