//! Applies saved resource controls before recovery and watches app starts/exits while serving.
use crate::chats::Chats;
use gathr::{Error, event::Event, local::running};
use std::{sync::Arc, time::Duration};

pub async fn apply(chats: &Arc<Chats>) -> Result<(), Error> {
    let settings = chats
        .writer
        .call(|c| running::read(c))
        .await
        .ok_or_else(|| Error::Other("Local settings could not be read".into()))??;
    chats.local.set_idle_timeout(
        (settings.local_idle_seconds > 0)
            .then(|| Duration::from_secs(settings.local_idle_seconds.into())),
    );
    let processes = if settings.local_pause_apps.is_empty() {
        Vec::new()
    } else {
        running::processes().await?
    };
    let applied = chats
        .writer
        .call(move |c| {
            if running::read(c)? != settings {
                return Ok(None);
            }
            running::reconcile(c, &settings, &processes, &gathr::ids::trace_id()).map(Some)
        })
        .await
        .ok_or_else(|| Error::Other("App pauses could not be saved".into()))??;
    if let Some(applied) = applied
        && applied.changed
    {
        chats.pauses_changed().await;
        if let Some(reason) = applied.started.first() {
            chats
                .stop_now("local", reason, crate::turns::STOP_NOW, None)
                .await;
        }
    }
    Ok(())
}

pub async fn every(chats: Arc<Chats>) {
    let mut tick = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(2),
        Duration::from_secs(2),
    );
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut failed = false;
    loop {
        tick.tick().await;
        match apply(&chats).await {
            Ok(()) => failed = false,
            Err(error) => {
                if !failed {
                    chats.writer.record(
                        Event::point("gathr.local.app_pause")
                            .error("scan")
                            .attr("why", error.to_string()),
                    );
                }
                failed = true;
            }
        }
    }
}
