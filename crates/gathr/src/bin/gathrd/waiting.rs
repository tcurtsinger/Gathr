//! The looks at the agents' waits (`gathr::waits`), on the scheduled look's tick: each open wait is looked at every 2
//! minutes, each look on a task of its own. A wait that ends wakes its agent as a terminal's end does
//! (`terminal_wake`): one turn in that chat, queued as a turn Gathr starts (`Chats::start`). Each change sends the
//! chat's `background` live, where its wait is a row.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gathr::event::Event;
use gathr::waits::{self, How, Look, Wait};
use serde_json::json;

use crate::chats::Chats;

/// A round of looks is under way: the next tick skips, so a look that runs long is never started twice.
static LOOKING: AtomicBool = AtomicBool::new(false);

/// Looks at each open wait that is due, unless the last round still runs.
pub fn look(chats: &Arc<Chats>) {
    if LOOKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let chats = chats.clone();
    tokio::spawn(async move {
        round(&chats).await;
        LOOKING.store(false, Ordering::Release);
    });
}

async fn round(chats: &Arc<Chats>) {
    let open = match chats.writer.call(|c| waits::open(c)).await {
        Some(Ok(open)) => open,
        Some(Err(e)) => return failed(chats, None, &e.to_string()),
        None => return,
    };
    let now = gathr::ids::now_us();
    let every = waits::every().as_micros() as i64;
    let due: Vec<Wait> = open
        .into_iter()
        .filter(|w| w.gone || now >= w.until_us || now - w.looked_us >= every)
        .collect();
    if due.is_empty() {
        return;
    }
    let vars = gathr::run::fresh().await;
    let mut looks = tokio::task::JoinSet::new();
    for wait in due {
        let (chats, vars) = (chats.clone(), vars.clone());
        looks.spawn(async move { one(&chats, wait, &vars).await });
    }
    while looks.join_next().await.is_some() {}
}

/// One wait: ended when its chat or agent is gone or its limit passed, else looked at.
async fn one(chats: &Arc<Chats>, mut wait: Wait, vars: &gathr::platform::env::Vars) {
    if wait.gone {
        return settle(chats, wait, How::Stopped).await;
    }
    if gathr::ids::now_us() >= wait.until_us {
        return settle(chats, wait, How::TimedOut).await;
    }
    let (ran, last) = match waits::look(&wait.check, &wait.folder, vars, waits::cap()).await {
        Look::Passed(_) => return settle(chats, wait, How::Ready).await,
        Look::Fails(last) => (true, last),
        Look::CantRun(why) => (false, why),
    };
    let (id, said) = (wait.id.clone(), last.clone());
    let fails = chats
        .writer
        .call(move |c| waits::looked(c, &id, ran, &said))
        .await;
    match fails {
        Some(Ok(fails)) if fails >= waits::MOST_FAILS => {
            wait.last = Some(last);
            settle(chats, wait, How::CantCheck).await;
        }
        Some(Ok(_)) => publish(chats, &wait.chat).await,
        Some(Err(e)) => failed(chats, Some(&wait.chat), &e.to_string()),
        None => {}
    }
}

/// Ends the wait as `how`, and starts the turn it wakes its agent with.
async fn settle(chats: &Arc<Chats>, wait: Wait, how: How) {
    let chat = wait.chat.clone();
    let ended = chats
        .writer
        .call(move |c| {
            let tx = c.transaction()?;
            let start = waits::end(&tx, &wait, how)?;
            if let Some(start) = &start {
                Event::point("gathr.turn.wait")
                    .trace(&start.trace)
                    .chat(&start.chat)
                    .ok()
                    .attr("gathr.turn.id", start.turn.as_str())
                    .attr("gen_ai.agent.id", start.agent.as_str())
                    .attr("how", how.as_str())
                    .insert(&tx)?;
            }
            tx.commit()?;
            Ok::<_, gathr::Error>(start)
        })
        .await;
    match ended {
        Some(Ok(start)) => {
            chats.start(start.into_iter().collect());
            publish(chats, &chat).await;
        }
        Some(Err(e)) => failed(chats, Some(&chat), &e.to_string()),
        None => {}
    }
}

/// Sends the chat's Background list live, its waits among its rows.
pub async fn publish(chats: &Arc<Chats>, chat: &str) {
    let c = chat.to_string();
    let listed = chats
        .writer
        .call(move |conn| gathr::background::in_chat(conn, &c))
        .await;
    match listed {
        Some(Ok(rows)) => {
            chats.publish(json!({ "type": "background", "chat": chat, "background": rows }))
        }
        Some(Err(e)) => failed(chats, Some(chat), &e.to_string()),
        None => {}
    }
}

fn failed(chats: &Chats, chat: Option<&str>, why: &str) {
    let mut event = Event::point("gathr.wait.look")
        .trace(&gathr::ids::trace_id())
        .error("sqlite")
        .attr("why", why);
    if let Some(chat) = chat {
        event = event.chat(chat);
    }
    chats.writer.record(event);
}
