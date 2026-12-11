use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;
use tokio::task::{Id, JoinSet};
use tokio_stream::StreamExt;
use tokio_util::time::DelayQueue;
use tokio_util::time::delay_queue::Key;

#[derive(Default)]
pub(super) struct RefreshSchedule {
    queue: DelayQueue<String>,
    keys: HashMap<String, Key>,
}

impl RefreshSchedule {
    pub(super) fn schedule(&mut self, url: &str, delay: Duration) {
        match self.keys.get(url) {
            Some(key) => self.queue.reset(key, delay),
            None => {
                let key = self.queue.insert(url.to_owned(), delay);
                self.keys.insert(url.to_owned(), key);
            }
        }
    }

    pub(super) fn unschedule(&mut self, url: &str) {
        if let Some(key) = self.keys.remove(url) {
            self.queue.remove(&key);
        }
    }

    pub(super) async fn next(&mut self) -> Option<String> {
        let expired = self.queue.next().await?;
        let key = expired.key();
        let url = expired.into_inner();
        let recorded = self.keys.remove(&url);
        debug_assert_eq!(
            recorded,
            Some(key),
            "queued key for {}",
            crate::logging::url_for_log(&url)
        );
        Some(url)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.queue.len()
    }

    #[cfg(test)]
    pub(super) fn deadline(&self, url: &str) -> Option<tokio::time::Instant> {
        self.keys.get(url).map(|key| self.queue.deadline(key))
    }
}

#[derive(Default)]
pub(super) struct RefreshTasks {
    tasks: JoinSet<()>,
    urls: HashMap<Id, String>,
}

impl RefreshTasks {
    pub(super) fn start<F>(&mut self, url: String, refresh: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        if self.urls.values().any(|running| *running == url) {
            return;
        }
        let id = self.tasks.spawn(refresh).id();
        let previous = self.urls.insert(id, url);
        debug_assert!(previous.is_none(), "task id {id} is already tracked");
    }

    pub(super) async fn next_finished(&mut self) -> Option<String> {
        let id = match self.tasks.join_next_with_id().await? {
            Ok((id, ())) => id,
            Err(error) => {
                tracing::warn!(
                    target: "sf_core::crl",
                    error_type = std::any::type_name_of_val(&error),
                    panicked = error.is_panic(),
                    "CRL background refresh task failed"
                );
                tracing::debug!(
                    target: "sf_core::crl",
                    %error,
                    "CRL background refresh task failed"
                );
                error.id()
            }
        };
        self.urls.remove(&id)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.tasks.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::Instant;

    const HOUR: Duration = Duration::from_secs(3600);

    #[tokio::test(start_paused = true)]
    async fn should_drop_a_due_url_from_the_schedule() {
        let mut schedule = RefreshSchedule::default();
        schedule.schedule("a", Duration::ZERO);

        assert_eq!(schedule.next().await.as_deref(), Some("a"));
        assert!(schedule.is_empty());
        assert_eq!(schedule.deadline("a"), None);

        schedule.schedule("a", HOUR);
        assert_eq!(schedule.deadline("a"), Some(Instant::now() + HOUR));
    }

    #[tokio::test(start_paused = true)]
    async fn should_move_the_deadline_of_a_scheduled_url() {
        let mut schedule = RefreshSchedule::default();
        schedule.schedule("a", HOUR);
        schedule.schedule("a", Duration::from_secs(60));

        assert_eq!(schedule.len(), 1);
        assert_eq!(
            schedule.deadline("a"),
            Some(Instant::now() + Duration::from_secs(60))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn should_hand_out_only_urls_that_are_still_scheduled() {
        let mut schedule = RefreshSchedule::default();
        schedule.schedule("a", Duration::from_secs(1));
        schedule.schedule("b", Duration::from_secs(2));
        schedule.unschedule("a");

        assert_eq!(schedule.next().await.as_deref(), Some("b"));
        assert!(schedule.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn should_ignore_unscheduling_a_url_that_is_not_scheduled() {
        let mut schedule = RefreshSchedule::default();
        schedule.schedule("a", HOUR);

        schedule.unschedule("b");

        assert_eq!(schedule.len(), 1);
        assert_eq!(schedule.deadline("a"), Some(Instant::now() + HOUR));
    }

    #[tokio::test(start_paused = true)]
    async fn should_schedule_a_url_again_after_unscheduling_it() {
        let mut schedule = RefreshSchedule::default();
        schedule.schedule("a", HOUR);
        schedule.unschedule("a");

        schedule.schedule("a", Duration::from_secs(60));

        assert_eq!(schedule.len(), 1);
        assert_eq!(
            schedule.deadline("a"),
            Some(Instant::now() + Duration::from_secs(60))
        );
        assert_eq!(schedule.next().await.as_deref(), Some("a"));
        assert!(schedule.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn should_not_touch_another_url_when_unscheduling_a_handed_out_url() {
        let mut schedule = RefreshSchedule::default();
        schedule.schedule("a", Duration::ZERO);
        assert_eq!(schedule.next().await.as_deref(), Some("a"));
        schedule.schedule("b", HOUR);

        schedule.unschedule("a");

        assert_eq!(schedule.len(), 1);
        assert_eq!(schedule.deadline("b"), Some(Instant::now() + HOUR));
    }

    #[tokio::test]
    async fn should_not_start_a_second_refresh_for_a_url_that_is_running() {
        let mut tasks = RefreshTasks::default();
        let (release, released) = tokio::sync::oneshot::channel::<()>();
        tasks.start("a".into(), async {
            let _ = released.await;
        });

        tasks.start("a".into(), async {});

        assert_eq!(tasks.len(), 1);
        let _ = release.send(());
        assert_eq!(tasks.next_finished().await.as_deref(), Some("a"));
        assert!(tasks.is_empty());
    }

    #[tokio::test]
    async fn should_start_a_refresh_again_once_the_previous_one_finished() {
        let mut tasks = RefreshTasks::default();
        tasks.start("a".into(), async {});
        assert_eq!(tasks.next_finished().await.as_deref(), Some("a"));

        tasks.start("a".into(), async {});

        assert_eq!(tasks.len(), 1);
    }

    #[tokio::test]
    #[tracing_test::traced_test]
    async fn should_hand_back_the_url_of_a_refresh_that_panicked() {
        let mut tasks = RefreshTasks::default();
        tasks.start("a".into(), async { panic!("refresh task bug") });

        assert_eq!(tasks.next_finished().await.as_deref(), Some("a"));
        assert!(tasks.is_empty());
        assert!(logs_contain("CRL background refresh task failed"));
        assert!(logs_contain("panicked=true"));
    }
}
