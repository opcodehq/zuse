//! Apps that ask over the relay. The owner answers in Zuse and picks projects
//! there, so the owner's key never travels. The app's page shows the same code.
use super::*;
use crate::direct_access::confirmation_code;

const LIFETIME: i64 = 5 * 60;
const MAX_WAITING: usize = 8;

enum Answer {
    Waiting,
    Allowed(String),
    Denied,
}
struct Asking {
    id: String,
    /// Known to the app's page only.
    waiting: String,
    code: String,
    name: String,
    request: Value,
    expires_at: i64,
    answer: Answer,
}
pub(crate) struct Asked {
    list: Mutex<Vec<Asking>>,
    shown: watch::Sender<Vec<Value>>,
}
impl Default for Asked {
    fn default() -> Self {
        Self {
            list: Mutex::default(),
            shown: watch::Sender::new(vec![]),
        }
    }
}
impl Asked {
    /// Every change ends here, so what is shown never lags behind.
    fn with<T>(&self, change: impl FnOnce(&mut Vec<Asking>) -> T) -> T {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|asking| asking.expires_at > now());
        let result = change(&mut list);
        let shown: Vec<Value> = list
            .iter()
            .filter(|asking| matches!(asking.answer, Answer::Waiting))
            .map(|asking| {
                let returns = asking.request["redirect_uri"]
                    .as_str()
                    .and_then(|uri| url::Url::parse(uri).ok())
                    .and_then(|uri| uri.host_str().map(str::to_owned));
                let runs = asking.request["scope"]
                    .as_str()
                    .is_some_and(|scope| scope.split_whitespace().any(|s| s == "execute"));
                json!({"kind":"app","id":asking.id,"name":asking.name,"code":asking.code,"returnsTo":returns,"canRun":runs})
            })
            .collect();
        self.shown.send_if_modified(|current| {
            let changed = *current != shown;
            *current = shown;
            changed
        });
        result
    }
    pub(crate) fn waiting(&self) -> Vec<Value> {
        self.with(|_| {});
        self.shown.borrow().clone()
    }
    pub(crate) fn watch(&self) -> watch::Receiver<Vec<Value>> {
        self.shown.subscribe()
    }
}
impl Access {
    /// The page's side: a new request.
    pub(super) fn ask(&self, request: &Value) -> Result<Value> {
        let field = |name: &str| request[name].as_str().unwrap_or("");
        let client = self.client(field("client_id"), field("redirect_uri"))?;
        let name: String = client
            .client_name
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let asking = Asking {
            id: uuid::Uuid::new_v4().to_string(),
            waiting: uuid::Uuid::new_v4().simple().to_string(),
            code: confirmation_code(),
            name,
            request: request.clone(),
            expires_at: now() + LIFETIME,
            answer: Answer::Waiting,
        };
        let reply = json!({"waiting":asking.waiting,"code":asking.code,"name":asking.name});
        self.asked.with(|list| {
            // Reloading the page asks again; one request per app is enough.
            list.retain(|other| {
                !matches!(other.answer, Answer::Waiting)
                    || other.request["client_id"] != request["client_id"]
            });
            ensure!(list.len() < MAX_WAITING, "Too many apps are waiting");
            list.push(asking);
            Ok(())
        })?;
        // It leaves the screen when it expires, also if nobody asks again.
        let asked = self.asked.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                tokio::time::sleep(Duration::from_secs(LIFETIME as u64 + 1)).await;
                asked.waiting();
            });
        }
        Ok(reply)
    }
    /// The page's side: how it stands.
    pub(super) fn asked(&self, waiting: &str) -> Value {
        self.asked.with(|list| {
            let Some(asking) = list.iter().find(|asking| asking.waiting == waiting) else {
                return json!({"state":"expired"});
            };
            match &asking.answer {
                Answer::Waiting => json!({"state":"waiting"}),
                Answer::Denied => json!({"state":"denied"}),
                Answer::Allowed(redirect) => json!({"state":"allowed","redirect":redirect}),
            }
        })
    }
    pub(super) fn deny(&self, id: &str) {
        self.asked.with(|list| {
            if let Some(asking) = list.iter_mut().find(|asking| asking.id == id) {
                asking.answer = Answer::Denied;
            }
        });
    }
    pub(super) fn request_of(&self, id: &str) -> Option<Value> {
        self.asked.with(|list| {
            let asking = list.iter().find(|asking| asking.id == id)?;
            matches!(asking.answer, Answer::Waiting).then(|| asking.request.clone())
        })
    }
    /// `code` is what `authorize` made for this request.
    pub(super) fn allow(&self, id: &str, code: &Value) -> Result<()> {
        self.asked.with(|list| {
            let asking = list
                .iter_mut()
                .find(|asking| asking.id == id)
                .ok_or_else(|| anyhow::anyhow!("This request is no longer waiting"))?;
            let mut target = url::Url::parse(code["redirectUri"].as_str().unwrap_or(""))?;
            target
                .query_pairs_mut()
                .append_pair("code", code["code"].as_str().unwrap_or(""));
            if let Some(state) = asking.request["state"].as_str() {
                target.query_pairs_mut().append_pair("state", state);
            }
            asking.answer = Answer::Allowed(target.into());
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_page_that_asked_gets_the_answer_and_only_once_allowed() {
        let root = tempfile::tempdir().unwrap();
        let access = Access::open(root.path()).unwrap();
        let back = "https://app.example/callback";
        let client = access
            .register(&json!({"client_name":"App","redirect_uris":[back]}))
            .unwrap();
        let request = json!({"client_id":client["client_id"],"redirect_uri":back,"state":"s 1","scope":"read"});
        access.ask(&request).unwrap();
        // Reloading the page replaces its request.
        let page = access.ask(&request).unwrap();
        let shown = access.asked.waiting();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0]["code"], page["code"]);
        assert_eq!(shown[0]["returnsTo"], "app.example");
        assert_eq!(shown[0]["canRun"], false);
        // What the owner sees can't be used to fetch the answer.
        assert!(
            !shown[0]
                .to_string()
                .contains(page["waiting"].as_str().unwrap())
        );
        let waiting = page["waiting"].as_str().unwrap();
        assert_eq!(access.asked(waiting)["state"], "waiting");

        let id = shown[0]["id"].as_str().unwrap();
        access
            .allow(id, &json!({"code":"c0de","redirectUri":back}))
            .unwrap();
        assert_eq!(
            access.asked(waiting)["redirect"],
            format!("{back}?code=c0de&state=s+1")
        );
        assert!(access.asked.waiting().is_empty());
        assert!(access.request_of(id).is_none());
        assert_eq!(access.asked("other")["state"], "expired");
    }
}
