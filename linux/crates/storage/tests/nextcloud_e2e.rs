//! Against a real Nextcloud, only when `CARRY_NC_E2E` names one (http://localhost:8088 from the
//! Docker image in README-linux.md), with `CARRY_NC_USER` / `CARRY_NC_PASSWORD` (an account; the
//! test makes its own app password through OCS).

mod common;

use carry_core::glob::Skip;
use carry_core::model::StorageKind;
use carry_core::moving::move_library;
use carry_core::run::{Ctx, run};
use carry_core::storage::{MemStorage, Storage};
use carry_core::{Code, library};
use carry_storage::nextcloud::{self, Nextcloud};

fn server() -> Option<(String, String, String)> {
    let s = std::env::var("CARRY_NC_E2E").ok()?;
    // SAFETY: set before any thread of this test reads it
    unsafe { std::env::set_var("CARRY_ALLOW_LOCAL", "1") };
    Some((
        s,
        std::env::var("CARRY_NC_USER").unwrap_or("admin".into()),
        std::env::var("CARRY_NC_PASSWORD").unwrap_or("carrytest123".into()),
    ))
}

fn app_password(server: &str, user: &str, password: &str) -> String {
    let v: serde_json::Value = ureq::get(format!(
        "{server}/ocs/v2.php/core/getapppassword?format=json"
    ))
    .header("OCS-APIRequest", "true")
    .header(
        "Authorization",
        format!(
            "Basic {}",
            base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                format!("{user}:{password}")
            )
        ),
    )
    .call()
    .unwrap()
    .into_body()
    .read_to_string()
    .map(|t| serde_json::from_str(&t).unwrap())
    .unwrap();
    v["ocs"]["data"]["apppassword"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn real_nextcloud() {
    let Some((srv, user, password)) = server() else {
        eprintln!("CARRY_NC_E2E not set: skipped");
        return;
    };
    let account = nextcloud::account(&srv, &user, &app_password(&srv, &user, &password)).unwrap();
    assert_eq!(account.user, user);

    // two devices, each with its own client (and app password), like two machines
    let a = Nextcloud::new(&account);
    let other = nextcloud::account(&srv, &user, &app_password(&srv, &user, &password)).unwrap();
    let b = Nextcloud::new(&other);
    a.delete("").unwrap();
    common::two_devices(&a, &b);

    // same-size writes within one second: a stale tag must still be refused every time
    for i in 0..6 {
        let (_, tag) = a.get("race.json").unwrap().unwrap_or_default();
        let tag = (!tag.is_empty()).then_some(tag);
        assert!(
            a.put_if(
                "race.json",
                format!("{{\"n\":{i}}}").as_bytes(),
                tag.as_deref()
            )
            .unwrap()
        );
        assert!(
            !b.put_if("race.json", b"{\"n\":9}", tag.as_deref()).unwrap(),
            "write {i}"
        );
    }

    // a rev retry against the real ETags: b writes state.json while a is mid-run
    let da = common::Device::new("deva");
    da.write("x.sav", b"x", common::T1);
    let skip = Skip::new::<&str>(&[]);
    let st_path = carry_core::model::state_path(common::SYNC);
    // what b writes meanwhile: the same state, one rev on
    let (data, _) = b.get(&st_path).unwrap().unwrap();
    let mut st: carry_core::model::State = serde_json::from_slice(&data).unwrap();
    st.rev += 1;
    let data = serde_json::to_vec(&st).unwrap();
    struct Racing<'a> {
        inner: &'a Nextcloud,
        other: &'a Nextcloud,
        data: Vec<u8>,
        done: std::sync::Mutex<bool>,
    }
    impl Storage for Racing<'_> {
        fn kind(&self) -> StorageKind {
            self.inner.kind()
        }
        fn get(&self, p: &str) -> carry_core::Result<Option<(Vec<u8>, String)>> {
            self.inner.get(p)
        }
        fn version(&self, p: &str) -> carry_core::Result<Option<String>> {
            self.inner.version(p)
        }
        fn put_if(&self, p: &str, d: &[u8], e: Option<&str>) -> carry_core::Result<bool> {
            if !std::mem::replace(&mut *self.done.lock().unwrap(), true) {
                let (_, tag) = self.other.get(p).unwrap().unwrap();
                assert!(self.other.put_if(p, &self.data, Some(&tag)).unwrap());
            }
            self.inner.put_if(p, d, e)
        }
        fn upload(&self, p: &str, s: &std::path::Path, m: Option<&str>) -> carry_core::Result<()> {
            self.inner.upload(p, s, m)
        }
        fn mark(&self, p: &str) -> carry_core::Result<Option<String>> {
            self.inner.mark(p)
        }
        fn download(&self, p: &str, d: &mut dyn std::io::Write) -> carry_core::Result<bool> {
            self.inner.download(p, d)
        }
        fn rename(&self, f: &str, t: &str) -> carry_core::Result<bool> {
            self.inner.rename(f, t)
        }
        fn copy(&self, f: &str, t: &str) -> carry_core::Result<bool> {
            self.inner.copy(f, t)
        }
        fn delete(&self, p: &str) -> carry_core::Result<()> {
            self.inner.delete(p)
        }
        fn list(&self, d: &str) -> carry_core::Result<Vec<(String, u64)>> {
            self.inner.list(d)
        }
    }
    let racing = Racing {
        inner: &a,
        other: &b,
        data,
        done: Default::default(),
    };
    let rev = common::state(&a).rev;
    let mut ctx = Ctx::new(&racing, common::SYNC, da.dir.path(), "deva", &skip);
    ctx.now = &common::now;
    let out = run(&ctx, &da.base).unwrap();
    assert!(out.state.files.contains_key("x.sav"));
    assert_eq!(
        common::state(&a).rev,
        rev + 2,
        "b's write, then a's retried one"
    );

    // an encrypted sync through the real server (marks, sealed blobs, hidden names)
    common::encrypted(&a, &b, true);

    // moving the library away and back keeps every byte
    library::update(&a, |l| {
        l.keep_versions = 30;
        true
    })
    .unwrap();
    let mem = MemStorage::new(StorageKind::Drive);
    let tmp = tempfile::tempdir().unwrap();
    move_library(&a, &mem, "deva", common::now(), tmp.path(), &|_| {}).unwrap();
    let (old, _) = library::read(&a).unwrap();
    assert_eq!(old.moved.unwrap().to, StorageKind::Drive);
    let listed: Vec<_> = a.list("").unwrap();
    assert_eq!(
        listed.iter().filter(|(p, _)| p != "carry.json").count(),
        mem.paths().iter().filter(|p| *p != "carry.json").count()
    );

    // Login Flow v2's first step on the real server; then cancelled (no browser here)
    let opened = std::sync::Mutex::new(String::new());
    let e = nextcloud::sign_in(
        &srv,
        &|url| {
            *opened.lock().unwrap() = url.to_string();
            Ok(())
        },
        &|| !opened.lock().unwrap().is_empty(),
    )
    .unwrap_err();
    assert_eq!(e.code, Code::Cancelled);
    assert!(opened.lock().unwrap().contains("/login/v2/flow/"));

    a.delete("").unwrap();
}
