//! The desktop keyring, over the Secret Service D-Bus interface -- the one
//! libsecret speaks outside a sandbox, and the one Cordial reads the sessions
//! this app gives it from.
//!
//! The "plain" session algorithm: secrets cross the session bus unencrypted,
//! which only this user's processes can reach -- the same trade Cordial makes.

use std::collections::HashMap;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use futures_core::Stream;
use zbus::{Connection, ObjectPath, OwnedObjectPath, OwnedVariant, Proxy, Variant, block_on};

use super::{Attrs, KeyringError, Secrets};

const BUS: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE: &str = "org.freedesktop.Secret.Service";
const COLLECTION: &str = "org.freedesktop.Secret.Collection";
const ITEM: &str = "org.freedesktop.Secret.Item";
const PROMPT: &str = "org.freedesktop.Secret.Prompt";

/// How long an unlock prompt may go unanswered before the operation that
/// needed it gives up.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(180);

/// How long one call to the service may take. Every call here answers at
/// once (an unlock hands back a prompt rather than waiting on the user), so
/// one that does not is a hung keyring daemon, which would otherwise park a
/// launch or a session check for good.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// A secret as the Secret Service passes it: (session, parameters, value,
/// content type).
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

/// The Secret Service on the session bus.
pub struct DbusSecrets {
    conn: Connection,
}

impl DbusSecrets {
    pub fn connect() -> Result<Self, KeyringError> {
        let conn =
            block_on(zbus::connection::Builder::session().method_timeout(CALL_TIMEOUT).build())
                .map_err(service)?;
        Ok(DbusSecrets { conn })
    }

    async fn proxy<'a>(
        &self,
        path: impl Into<ObjectPath<'a>>,
        iface: &'a str,
    ) -> Result<Proxy<'a>, KeyringError> {
        Proxy::new(&self.conn, BUS, path.into(), iface).await.map_err(service)
    }

    async fn service(&self) -> Result<Proxy<'static>, KeyringError> {
        Proxy::new(&self.conn, BUS, SERVICE_PATH, SERVICE).await.map_err(service)
    }

    async fn default_collection(&self) -> Result<OwnedObjectPath, KeyringError> {
        let path: OwnedObjectPath =
            self.service().await?.call("ReadAlias", &("default",)).await.map_err(service)?;
        if path.as_str() == "/" {
            return Err(KeyringError::Service("there is no default keyring collection".into()));
        }
        Ok(path)
    }

    async fn session(&self) -> Result<OwnedObjectPath, KeyringError> {
        let (_, session): (OwnedVariant, OwnedObjectPath) = self
            .service()
            .await?
            .call("OpenSession", &("plain", Variant::from("")))
            .await
            .map_err(service)?;
        Ok(session)
    }

    /// Close a session [`Self::session`] opened. The service keeps every
    /// unclosed one until the connection drops, and a launch asks for the
    /// cookie every few seconds. Best-effort: the secret was already moved.
    async fn close(&self, session: &OwnedObjectPath) {
        if let Ok(p) = self.proxy(session.as_ref(), "org.freedesktop.Secret.Session").await {
            let _ = p.call::<_, _, ()>("Close", &()).await;
        }
    }

    /// Unlocked items carrying at least `attrs`: the service matches a
    /// subset, so an entry secret-tool wrote with an extra xdg:schema is
    /// found too.
    async fn search(&self, attrs: &Attrs) -> Result<Vec<OwnedObjectPath>, KeyringError> {
        let (unlocked, _locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
            self.service().await?.call("SearchItems", &(as_dict(attrs),)).await.map_err(service)?;
        Ok(unlocked)
    }

    /// A delete the service answers with a prompt has not happened: the item
    /// is still there, so it is an error rather than a quiet success.
    async fn delete_items(
        &self,
        items: impl IntoIterator<Item = OwnedObjectPath>,
    ) -> Result<(), KeyringError> {
        for item in items {
            let prompt: OwnedObjectPath = self
                .proxy(item.as_ref(), ITEM)
                .await?
                .call("Delete", &())
                .await
                .map_err(service)?;
            if prompt.as_str() != "/" {
                return Err(KeyringError::Locked(
                    "the keyring is locked -- unlock it and try again".into(),
                ));
            }
        }
        Ok(())
    }

    /// Run a prompt the service handed back, and wait for its answer.
    fn prompt(&self, path: &OwnedObjectPath) -> Result<(), KeyringError> {
        let (prompt, mut completed) = block_on(async {
            let prompt = Proxy::new(&self.conn, BUS, path.clone().into_inner(), PROMPT).await?;
            // Subscribe before prompting: the answer may come back at once.
            let completed = prompt.receive_signal("Completed").await?;
            Ok::<_, zbus::Error>((prompt, completed))
        })
        .map_err(service)?;
        let (tx, rx) = mpsc::channel();
        // The signal stream has no timeout of its own, so it waits on a
        // thread of its own. An unanswered prompt leaves that thread parked
        // until the prompt is closed, which ends it.
        thread::spawn(move || {
            let dismissed = block_on(poll_fn(|cx| Pin::new(&mut completed).poll_next(cx)))
                .and_then(|m| m.body().deserialize::<(bool, OwnedVariant)>().ok())
                .map(|(dismissed, _)| dismissed);
            let _ = tx.send(dismissed);
        });
        block_on(prompt.call::<_, _, ()>("Prompt", &("",))).map_err(service)?;
        match rx.recv_timeout(PROMPT_TIMEOUT) {
            Ok(Some(false)) => Ok(()),
            Ok(Some(true)) => {
                Err(KeyringError::Locked("the keyring unlock prompt was dismissed".into()))
            }
            Ok(None) => Err(KeyringError::Locked("the keyring prompt went away unanswered".into())),
            Err(_) => Err(KeyringError::Locked(format!(
                "the keyring did not unlock within {}s",
                PROMPT_TIMEOUT.as_secs()
            ))),
        }
    }
}

impl Secrets for DbusSecrets {
    fn lookup(&self, attrs: &Attrs) -> Result<Option<String>, KeyringError> {
        block_on(async {
            let Some(item) = self.search(attrs).await?.into_iter().next() else {
                return Ok(None);
            };
            let session = self.session().await?;
            let secrets: Result<HashMap<OwnedObjectPath, Secret>, _> = self
                .service()
                .await?
                .call("GetSecrets", &(vec![item.clone()], session.clone()))
                .await;
            self.close(&session).await;
            let secrets = secrets.map_err(service)?;
            Ok(secrets
                .get(&item)
                .map(|(_, _, value, _)| String::from_utf8_lossy(value).into_owned()))
        })
    }

    /// The new item is created before any old one goes, so a store that
    /// fails (a locked keyring, a D-Bus error) leaves the session that was
    /// there rather than none. Other matches are then deleted rather than
    /// left to CreateItem's replace: that only replaces an item with the
    /// *same* attribute set, and an entry secret-tool wrote carries an extra
    /// xdg:schema, so it would survive beside the new one as a stale second
    /// answer to every lookup.
    fn store(&self, attrs: &Attrs, label: &str, secret: &str) -> Result<(), KeyringError> {
        block_on(async {
            let before = self.search(attrs).await?;
            let collection = self.default_collection().await?;
            let props: HashMap<&str, Variant<'_>> = HashMap::from([
                ("org.freedesktop.Secret.Item.Label", Variant::from(label)),
                ("org.freedesktop.Secret.Item.Attributes", Variant::from(as_dict(attrs))),
            ]);
            let session = self.session().await?;
            let value: Secret = (
                session.clone(),
                Vec::new(),
                secret.as_bytes().to_vec(),
                "text/plain; charset=utf8".to_owned(),
            );
            let created: Result<(OwnedObjectPath, OwnedObjectPath), _> =
                match self.proxy(collection.as_ref(), COLLECTION).await {
                    Ok(p) => p.call("CreateItem", &(props, value, true)).await.map_err(service),
                    Err(e) => Err(e),
                };
            self.close(&session).await;
            let (item, prompt) = created?;
            if prompt.as_str() != "/" {
                return Err(KeyringError::Locked(
                    "the keyring is locked -- unlock it and try again".into(),
                ));
            }
            self.delete_items(before.into_iter().filter(|old| *old != item)).await
        })
    }

    fn clear(&self, attrs: &Attrs) -> Result<(), KeyringError> {
        block_on(async { self.delete_items(self.search(attrs).await?).await })
    }

    /// The login keyring is not necessarily unlocked: on a machine that
    /// autologins, PAM never sees a password, so every write fails until the
    /// user unlocks it. libsecret does not prompt on its own, so the unlock
    /// is asked for explicitly, which routes it through the desktop's prompter.
    fn unlock(&self) -> Result<(), KeyringError> {
        let prompt = block_on(async {
            let collection = self.default_collection().await?;
            let locked: bool = self
                .proxy(collection.as_ref(), COLLECTION)
                .await?
                .get_property("Locked")
                .await
                .map_err(service)?;
            if !locked {
                return Ok(None);
            }
            let (unlocked, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = self
                .service()
                .await?
                .call("Unlock", &(vec![collection],))
                .await
                .map_err(service)?;
            if !unlocked.is_empty() {
                return Ok(None);
            }
            if prompt.as_str() == "/" {
                return Err(KeyringError::Locked(
                    "the keyring stayed locked and offered no prompt".into(),
                ));
            }
            Ok(Some(prompt))
        })?;
        match prompt {
            Some(prompt) => self.prompt(&prompt),
            None => Ok(()),
        }
    }
}

fn as_dict(attrs: &Attrs) -> HashMap<&str, &str> {
    attrs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

fn service(e: zbus::Error) -> KeyringError {
    KeyringError::Service(e.to_string())
}

#[cfg(test)]
mod live {
    use super::*;

    /// Read-only check against the real session keyring: unlock, then look
    /// up the account named by RBXMGR_LIVE_LABEL. Prints only whether a
    /// cookie was found. Run by hand:
    /// `RBXMGR_LIVE_LABEL=<label> cargo test -p rbxmgr-core live -- --ignored`
    #[test]
    #[ignore = "needs a session bus and a real keyring"]
    fn reads_an_accounts_cookie_from_the_desktop_keyring() {
        let label = std::env::var("RBXMGR_LIVE_LABEL").expect("set RBXMGR_LIVE_LABEL");
        let secrets = DbusSecrets::connect().unwrap();
        secrets.unlock().unwrap();
        let attrs: Attrs = [("app", "rbxmgr"), ("account", label.as_str())]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into();
        let found = secrets.lookup(&attrs).unwrap();
        println!("cookie found: {}", found.is_some_and(|c| !c.trim().is_empty()));
        assert!(
            secrets.lookup(&[("app".into(), "rbxmgr-no-such".into())].into()).unwrap().is_none()
        );
    }
}
