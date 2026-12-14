use brockmann::{runtime::InputSender, ui::Input};
use serde_json::{json, Value};
use std::{
    sync::mpsc::{self, Receiver},
    thread::{self, JoinHandle},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub id: String,
    pub save: bool,
    pub directory: bool,
    pub title: String,
    pub suggested_name: Option<String>,
}

impl Request {
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        let id = value.get("id")?.as_str()?;
        if id.is_empty() || id.len() > 128 {
            return None;
        }
        let (save, directory) = match value.get("kind")?.as_str()? {
            "open" => (false, false),
            "save" => (true, false),
            "folder" => (false, true),
            _ => return None,
        };
        let title = match value.get("title") {
            Some(v) => v.as_str()?,
            None if save => "Save File",
            None if directory => "Open Folder",
            None => "Open File",
        };
        if title.is_empty() || title.len() > 256 || title.chars().any(char::is_control) {
            return None;
        }
        let suggested_name = match value.get("name") {
            None => None,
            Some(v) => {
                let name = v.as_str()?;
                if !save || name.is_empty() || name.len() > 255 || name == "." || name == ".."
                    || name.contains(['/', '\\']) || name.chars().any(char::is_control)
                {
                    return None;
                }
                Some(name.to_owned())
            }
        };
        Some(Self { id: id.into(), save, directory, title: title.into(), suggested_name })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Selected(String),
    Cancelled,
    Failed(&'static str),
}

impl Outcome {
    fn value(self) -> Value {
        match self {
            Self::Selected(path) => json!({"status":"selected","path":path}),
            Self::Cancelled => json!({"status":"cancelled","path":null}),
            Self::Failed(message) => json!({"status":"error","path":null,"message":message}),
        }
    }
}

struct Pending {
    id: String,
    result: Receiver<Outcome>,
    worker: Option<JoinHandle<()>>,
    #[cfg(target_os = "linux")]
    cancel: async_channel::Sender<()>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        self.cancel.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
pub(crate) struct Picker {
    input: Option<InputSender>,
    pending: Option<Pending>,
}
impl Picker {
    pub(crate) fn connected(&mut self, input: InputSender) {
        self.input = Some(input);
    }

    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn start(&mut self, request: Request) -> Option<(String, Value)> {
        if self.busy() {
            return None;
        }
        let (sender, result) = mpsc::channel();
        #[cfg(target_os = "linux")]
        let (cancel, stopped) = async_channel::bounded(1);
        let id = request.id.clone();
        let wake = self.input.clone();
        let worker = thread::Builder::new().name("jgui-file-picker".into()).spawn(move || {
            #[cfg(target_os = "linux")]
            let outcome = futures_lite::future::block_on(futures_lite::future::race(
                portal::choose(&request),
                async {
                    let _ = stopped.recv().await;
                    Outcome::Cancelled
                },
            ));
            #[cfg(not(target_os = "linux"))]
            let outcome = {
                let _ = request;
                Outcome::Failed("Native file dialogs are not supported on this platform")
            };
            let _ = sender.send(outcome);
            if let Some(wake) = wake {
                wake.send(Input::Refresh);
            }
        });
        match worker {
            Ok(worker) => {
                self.pending = Some(Pending {
                    id, result, worker: Some(worker),
                    #[cfg(target_os = "linux")]
                    cancel,
                });
                None
            }
            Err(_) => Some((id, Outcome::Failed("Could not start the file picker").value())),
        }
    }

    pub(crate) fn poll(&mut self) -> Option<(String, Value)> {
        let pending = self.pending.as_ref()?;
        let outcome = match pending.result.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Outcome::Failed("File picker ended unexpectedly"),
        };
        self.pending.take().map(|pending| (pending.id.clone(), outcome.value()))
    }
}

#[cfg(target_os = "linux")]
mod portal {
    use super::{Outcome, Request};
    use futures_lite::{future, StreamExt};
    use std::{collections::HashMap, time::Duration};
    use zbus::{zvariant::{OwnedObjectPath, OwnedValue, Value}, Connection, Proxy};

    const SERVICE: &str = "org.freedesktop.portal.Desktop";
    const DESKTOP: &str = "/org/freedesktop/portal/desktop";
    const REQUEST: &str = "org.freedesktop.portal.Request";

    pub(super) async fn choose(request: &Request) -> Outcome {
        future::race(
            choose_impl(request),
            async {
                async_io::Timer::after(Duration::from_secs(600)).await;
                Outcome::Failed("File picker timed out")
            },
        ).await
    }

    async fn choose_impl(request: &Request) -> Outcome {
        match response(request).await {
            Ok(outcome) => outcome,
            Err(_) => Outcome::Failed("The Linux desktop file chooser is unavailable"),
        }
    }

    async fn response(request: &Request) -> zbus::Result<Outcome> {
        let connection = Connection::session().await?;
        exchange(&connection, SERVICE, request).await
    }

    async fn exchange(connection: &Connection, service: &str, request: &Request) -> zbus::Result<Outcome> {
        let caller = connection.unique_name().ok_or_else(|| zbus::Error::Failure("No session bus name".into()))?;
        let sender = caller.as_str().trim_start_matches(':').replace('.', "_");
        let token = "jgui_pick";
        let expected = format!("{DESKTOP}/request/{sender}/{token}");
        let result_proxy = Proxy::new(connection, service, expected.as_str(), REQUEST).await?;
        let mut results = result_proxy.receive_signal("Response").await?;
        let chooser = Proxy::new(connection, service, DESKTOP, "org.freedesktop.portal.FileChooser").await?;
        let mut options = HashMap::from([("handle_token", Value::from(token)), ("modal", Value::from(true))]);
        if request.directory {
            options.insert("directory", Value::from(true));
        }
        if let Some(name) = request.suggested_name.as_deref() {
            options.insert("current_name", Value::from(name));
        }
        let method = if request.save { "SaveFile" } else { "OpenFile" };
        // No X11/Wayland parent handle is exported by the current Brockmann host.
        let handle: OwnedObjectPath = chooser.call(method, &("", request.title.as_str(), options)).await?;
        if handle.as_str() != expected {
            return Ok(Outcome::Failed("The desktop portal returned an unexpected request handle"));
        }
        let Some(message) = results.next().await else {
            return Ok(Outcome::Failed("The desktop portal closed the request without a result"));
        };
        let (status, mut values): (u32, HashMap<String, OwnedValue>) = message.body().deserialize()?;
        let uris = values.remove("uris").and_then(|v| Vec::<String>::try_from(v).ok());
        Ok(decode(status, uris))
    }

    fn decode(status: u32, uris: Option<Vec<String>>) -> Outcome {
        if status == 1 { return Outcome::Cancelled; }
        if status != 0 { return Outcome::Failed("The desktop portal did not complete the request"); }
        let path = uris.as_deref().and_then(|files| match files {
            [uri] => {
                let raw = uri.strip_prefix("file://")?;
                let raw = raw.strip_prefix("localhost").unwrap_or(raw);
                if !raw.starts_with('/') || raw.contains(['?', '#']) { return None; }
                let bytes = raw.as_bytes();
                if bytes.iter().enumerate().any(|(i, b)| {
                    *b == b'%' && !bytes.get(i + 1..i + 3)
                        .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
                }) { return None; }
                let path = percent_encoding::percent_decode_str(raw).decode_utf8().ok()?;
                (!path.contains('\0')).then(|| path.into_owned())
            }
            _ => None,
        });
        match path {
            Some(path) => Outcome::Selected(path),
            None => Outcome::Failed("The desktop portal did not return one local UTF-8 path"),
        }
    }

    #[cfg(test)]
    mod bus_tests {
        use super::*;
        use zbus::{connection, message::Header, zvariant::ObjectPath};

        struct MockChooser;
        #[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
        impl MockChooser {
            async fn open_file(
                &self, parent: &str, title: &str, options: HashMap<String, OwnedValue>,
                #[zbus(header)] header: Header<'_>, #[zbus(connection)] conn: &Connection,
            ) -> zbus::fdo::Result<OwnedObjectPath> {
                assert!(parent.is_empty());
                assert!(bool::try_from(&options["modal"]).unwrap());
                assert!(!options.contains_key("current_name"));
                assert_eq!(options.get("directory").map(|v| bool::try_from(v).unwrap()), if title == "Folder" { Some(true) } else { None });
                let success = title != "Cancel";
                self.reply(header, conn, options, success).await
            }
            async fn save_file(
                &self, _parent: &str, _title: &str, options: HashMap<String, OwnedValue>,
                #[zbus(header)] header: Header<'_>, #[zbus(connection)] conn: &Connection,
            ) -> zbus::fdo::Result<OwnedObjectPath> {
                assert_eq!(<&str>::try_from(&options["current_name"]).unwrap(), "Café.ject");
                self.reply(header, conn, options, true).await
            }
        }
        impl MockChooser {
            async fn reply(
                &self, header: Header<'_>, conn: &Connection, options: HashMap<String, OwnedValue>,
                success: bool,
            ) -> zbus::fdo::Result<OwnedObjectPath> {
                let caller = header.sender().unwrap();
                let sender = caller.as_str().trim_start_matches(':').replace('.', "_");
                let token = <&str>::try_from(&options["handle_token"]).unwrap();
                let path = format!("{DESKTOP}/request/{sender}/{token}");
                let mut results = HashMap::<&str, Value>::new();
                if success {
                    results.insert("uris", Value::from(vec!["file:///tmp/Caf%C3%A9%20test.ject"]));
                }
                // Signal *before* returning from the method to exercise the
                // request subscription ordering against the actual D-Bus layer.
                conn.emit_signal(Some(caller.as_str()), path.as_str(), REQUEST, "Response",
                    &(if success { 0u32 } else { 1u32 }, results)).await?;
                Ok(ObjectPath::try_from(path).unwrap().into())
            }
        }

        #[test]
        fn portal_round_trip_early_response() {
            futures_lite::future::block_on(async {
                let guid = zbus::Guid::generate();
                let (server, client) = connection::socket::Channel::pair();
                let _service = connection::Builder::authenticated_socket(server, guid.clone()).unwrap()
                    .p2p().unique_name(":1.55").unwrap()
                    .serve_at(DESKTOP, MockChooser).unwrap().build().await.unwrap();
                let client = connection::Builder::authenticated_socket(client, guid).unwrap()
                    .p2p().unique_name(":1.56").unwrap().build().await.unwrap();
                for (title, save) in [("Open", false), ("Folder", false), ("Cancel", false), ("Save", true)] {
                    let request = Request { id: title.into(), title: title.into(), save, directory: title == "Folder",
                        suggested_name: save.then(|| "Café.ject".into()) };
                    let result = future::race(
                        async { exchange(&client, ":1.55", &request).await.unwrap() },
                        async {
                            async_io::Timer::after(Duration::from_secs(4)).await;
                            Outcome::Failed("test timed out")
                        },
                    ).await;
                    let expected = if title == "Cancel" { Outcome::Cancelled } else {
                        Outcome::Selected("/tmp/Café test.ject".into())
                    };
                    assert_eq!(result, expected, "{title}");
                }
            });
        }
    }

    #[cfg(test)]
    #[test]
    fn response_distinguishes_cancel_errors_and_local_utf8_paths() {
        let with = |uri: &str| decode(0, Some(vec![uri.into()]));
        assert_eq!(decode(1, None), Outcome::Cancelled);
        assert!(matches!(decode(2, None), Outcome::Failed(_)));
        assert!(matches!(decode(0, None), Outcome::Failed(_)));
        assert_eq!(with("file:///tmp/Caf%C3%A9%20test.ject"), Outcome::Selected("/tmp/Café test.ject".into()));
        for invalid in ["https://example.com/a.ject", "file://elsewhere/tmp/test", "file:///tmp/bad%00name", "file:///tmp/%FF", "file:///tmp/path?extra"] {
            assert!(matches!(with(invalid), Outcome::Failed(_)), "{invalid}");
        }
    }
}

#[cfg(test)]
#[test]
fn accepts_save_basename_but_never_a_path() {
    assert_eq!(Request::parse(&json!({"id":"save","kind":"save","name":"Café.ject"})).unwrap().suggested_name.as_deref(), Some("Café.ject"));
    for invalid in ["../bad", "./bad", "sub/file", "a\\b", "bad\nname", "", ".", ".."] {
        assert!(Request::parse(&json!({"id":"save","kind":"save","name":invalid})).is_none());
    }
    assert!(Request::parse(&json!({"id":"open","kind":"open","name":"file.ject"})).is_none());
}
