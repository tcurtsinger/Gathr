//! An Antigravity account's Google sign-in. Google allows it only as the unmodified agy's own: Gathr asks agy to sign
//! in, agy opens the person's browser itself and keeps the sign-in in the account's folder, and Gathr never reads,
//! copies or moves it.
use super::*;
use gathr::accounts::Account;
use gathr::antigravity::{client::Client, command, copies};

pub async fn start(s: Arc<State>, t: Trace, account: Account) -> Answer {
    let sign_in = s.sign_ins.get(&account.id);
    let cancels = sign_in.running.lock().expect("never poisoned").cancels;
    let _one = sign_in.starting.lock().await;
    let failure = |why: String| failed(StatusCode::INTERNAL_SERVER_ERROR, &why, &t.0);
    let program = command::find(copies::storage(&s.data).program()).map_err(failure)?;
    let folder = account.folder(&s.data);
    let (mine, asks) = mpsc::unbounded_channel();
    let previous = {
        let mut running = sign_in.running.lock().expect("never poisoned");
        if running.cancels != cancels {
            return Ok(Json(json!({"cancelled":true})));
        }
        running.asks.replace(mine.clone())
    };
    stop(previous).await;
    // No page to give: agy opens the browser itself and says nothing until the person is done (1.5.23, run).
    let shown = json!({"state":"waiting"});
    sign_in.show(&s.chats, shown.clone());
    let started = Instant::now();
    let asked = async {
        let mut client = Client::start(&program, &folder).await?;
        match client
            .send("authenticate", json!({"methodId":"oauth-personal"}))
            .await
        {
            Ok(id) => Ok((client, id)),
            Err(why) => {
                super::close_gently(&s, client.engine).await;
                Err(why)
            }
        }
    };
    let (client, id) = match asked.await {
        Ok(asked) => asked,
        Err(why) => {
            codex::finish(&s, &sign_in, &mine, &t.0, started, Some(&why), false).await;
            return Err(failure(why));
        }
    };
    let job = Job {
        trace: t.0,
        started,
        mine,
        sign_in: sign_in.clone(),
    };
    tokio::spawn(watch(s.clone(), client, asks, id, job, folder));
    Ok(Json(shown))
}

/// Waits for agy's answer as long as the person takes. A Cancel or a newer sign-in closes agy's input: agy then ends
/// its sign-in and exits by itself (1.5.23, run).
async fn watch(
    s: Arc<State>,
    mut client: Client,
    mut asks: mpsc::UnboundedReceiver<Ask>,
    id: Value,
    job: Job,
    folder: std::path::PathBuf,
) {
    let Job {
        trace,
        started,
        mine,
        sign_in,
    } = job;
    let answered = tokio::select! {
        answer = client.answer(&id, "authenticate") => answer,
        Some(Ask::Cancel(done)) = asks.recv() => {
            super::close_gently(&s, client.engine).await;
            sign_in.show(&s.chats, Value::Null);
            let _ = done.send(());
            return;
        }
    };
    // It may still be saving the sign-in: never killed for that, only at shutdown.
    super::close_gently(&s, client.engine).await;
    let why = answered.err();
    if why.is_none() {
        s.chats.forgive(&folder);
    }
    codex::finish(&s, &sign_in, &mine, &trace, started, why.as_deref(), false).await;
}

/// agy's own sign-out, in the folder whose gate the caller holds.
pub async fn log_out(s: &State, folder: &std::path::Path) -> Result<(), String> {
    let program = command::find(copies::storage(&s.data).program())?;
    let mut client = Client::start(&program, folder).await?;
    let result = tokio::select! {
        r = client.request("logout", json!({})) => r.map(|_| ()),
        () = s.stopped() => Err(STOPPING.into()),
    };
    super::close_gently(s, client.engine).await;
    result
}
