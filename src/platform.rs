use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::AsyncApp;
use std::path::Path;

#[cfg(windows)]
pub(crate) fn apply_window_icon(window: &gpui_kit::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ffi::c_void;

    const IMAGE_ICON: u32 = 1;
    const LR_DEFAULTSIZE: u32 = 0x0040;
    const LR_SHARED: u32 = 0x8000;
    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;

    unsafe extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn LoadImageW(
            h_inst: *mut c_void,
            name: *const u16,
            r#type: u32,
            cx: i32,
            cy: i32,
            fu_load: u32,
        ) -> *mut c_void;
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return;
    };
    let hwnd = win.hwnd.get() as *mut c_void;

    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        // MAKEINTRESOURCEW(1): Win32 integer resource ID, not a dereferenced pointer.
        let res_id = std::ptr::without_provenance::<u16>(1);
        let big = LoadImageW(hinst, res_id, IMAGE_ICON, 0, 0, LR_DEFAULTSIZE | LR_SHARED);
        if !big.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG, big as isize);
        }
        let small = LoadImageW(
            hinst,
            res_id,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        );
        if !small.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL, small as isize);
        }
    }
}

pub(crate) const CRED_URL: &str = "https://www.deezer.com/deezer-gpui";
const CRED_USER: &str = "arl";

pub(crate) enum CredOp {
    Write { epoch: u64, arl: String },
    Delete { epoch: u64 },
}

pub(crate) fn saved_arl(
    (user, bytes): (String, Vec<u8>),
    path: &Path,
    epoch: u64,
    current_epoch: u64,
) -> Option<String> {
    if epoch != current_epoch || user != CRED_USER || !crate::storage::autologin_allowed(path) {
        return None;
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|s| !s.trim().is_empty())
}

pub(crate) trait CredBackend {
    async fn write(&mut self, arl: String) -> Result<(), String>;
    async fn delete(&mut self) -> Result<(), String>;
}

pub(crate) struct GpuiCredBackend {
    pub(crate) cx: AsyncApp,
}

impl CredBackend for GpuiCredBackend {
    async fn write(&mut self, arl: String) -> Result<(), String> {
        let task = self
            .cx
            .update(|cx| cx.write_credentials(CRED_URL, CRED_USER, arl.as_bytes()));
        task.await
            .map_err(|e| format!("Failed to save ARL to system keyring: {e}"))
    }

    async fn delete(&mut self) -> Result<(), String> {
        let result = self.cx.update(|cx| cx.delete_credentials(CRED_URL)).await;
        // CredDeleteW also reports failure when a skipped write left no entry.
        #[cfg(windows)]
        if result.is_err()
            && matches!(
                self.cx.update(|cx| cx.read_credentials(CRED_URL)).await,
                Ok(None)
            )
        {
            return Ok(());
        }
        result.map_err(|e| format!("Failed to remove ARL from system keyring: {e}"))
    }
}

/// Always run deletes in FIFO order, even if a newer login has already started.
pub(crate) async fn process_credential_ops(
    mut rx: UnboundedReceiver<CredOp>,
    current_epoch: impl Fn() -> u64,
    mut backend: impl CredBackend,
    autologin_path: Option<&Path>,
    mut on_result: impl FnMut(Result<(), String>),
) {
    while let Some(op) = rx.next().await {
        let result = match op {
            CredOp::Write { epoch, arl } => {
                if current_epoch() != epoch {
                    continue;
                }
                let Some(marker) =
                    autologin_path.and_then(|path| crate::storage::block_autologin(path).ok())
                else {
                    on_result(Err(
                        "Failed to prepare auto-login. Session was not saved.".into()
                    ));
                    continue;
                };
                let write_res = backend.write(arl).await;
                if current_epoch() != epoch {
                    continue;
                }
                write_res.and_then(|()| {
                    crate::storage::enable_autologin(marker)
                        .map_err(|_| "Failed to enable auto-login".into())
                })
            }
            CredOp::Delete { epoch } => {
                let result = backend.delete().await;
                if current_epoch() != epoch {
                    continue;
                }
                result
            }
        };
        on_result(result);
    }
}

#[cfg(test)]
mod tests {
    use super::{CRED_USER, CredBackend, CredOp, process_credential_ops, saved_arl};
    use crate::storage::{autologin_allowed, block_autologin, enable_autologin};
    use futures::FutureExt;
    use futures::channel::mpsc::unbounded;
    use futures::executor::block_on;
    use std::cell::Cell;

    #[derive(Default)]
    struct MockCredBackend<'a> {
        store: Option<String>,
        log: Vec<&'static str>,
        during_write: Option<&'a dyn Fn()>,
        stall_delete: bool,
        locked: bool,
    }

    impl CredBackend for &mut MockCredBackend<'_> {
        async fn write(&mut self, arl: String) -> Result<(), String> {
            self.log.push("write");
            if self.locked {
                return Err("locked".into());
            }
            if let Some(f) = self.during_write.take() {
                f();
            }
            self.store = Some(arl);
            Ok(())
        }

        async fn delete(&mut self) -> Result<(), String> {
            self.log.push("delete");
            if self.stall_delete {
                return std::future::pending().await;
            }
            if self.locked {
                return Err("locked".into());
            }
            self.store = None;
            Ok(())
        }
    }

    #[test]
    fn late_startup_read_cannot_replace_manual_login_or_logout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autologin.json");
        let read = |epoch| saved_arl((CRED_USER.into(), b"old".to_vec()), &path, 1, epoch);
        assert_eq!(read(1).as_deref(), Some("old"));
        assert_eq!(read(2), None);
        assert!(saved_arl(("other".into(), b"old".to_vec()), &path, 1, 1).is_none());
        let pending = block_autologin(&path).unwrap();
        block_autologin(&path).unwrap();
        enable_autologin(pending).unwrap();
        assert_eq!(read(1), None);
        std::fs::write(&path, b"broken").unwrap();
        assert!(!autologin_allowed(&path));
    }

    #[test]
    fn marker_failure_leaves_the_keyring_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autologin.json");
        std::fs::create_dir(&path).unwrap();
        let mut backend = MockCredBackend::default();
        let (tx, rx) = unbounded();
        tx.unbounded_send(CredOp::Write {
            epoch: 1,
            arl: "user_a".into(),
        })
        .unwrap();
        drop(tx);
        let mut failed = false;
        block_on(process_credential_ops(
            rx,
            || 1,
            &mut backend,
            Some(&path),
            |result| failed = result.is_err(),
        ));
        assert!(failed && backend.log.is_empty());
        assert!(!autologin_allowed(&path));
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn logout_skips_stale_writes_and_deletes_after_an_in_flight_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autologin.json");
        let epoch = Cell::new(1);
        let (tx, rx) = unbounded();
        for epoch in [0, 1] {
            tx.unbounded_send(CredOp::Write {
                epoch,
                arl: "user_a".into(),
            })
            .unwrap();
        }
        let logout = || {
            block_autologin(&path).unwrap();
            epoch.set(2);
            tx.unbounded_send(CredOp::Delete { epoch: 2 }).unwrap();
            tx.close_channel();
        };
        let mut backend = MockCredBackend {
            during_write: Some(&logout),
            ..Default::default()
        };
        block_on(process_credential_ops(
            rx,
            || epoch.get(),
            &mut backend,
            Some(&path),
            |result| result.unwrap(),
        ));
        assert_eq!(backend.log, ["write", "delete"]);
        assert_eq!(backend.store, None);
        assert!(!autologin_allowed(&path));
    }

    #[test]
    fn failed_delete_and_failed_save_keep_autologin_blocked_until_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autologin.json");
        let mut backend = MockCredBackend {
            store: Some("user_a".into()),
            locked: true,
            ..Default::default()
        };
        block_autologin(&path).unwrap();
        let mut errors = Vec::new();
        for stalled in [true, false] {
            backend.stall_delete = stalled;
            let (tx, rx) = unbounded();
            tx.unbounded_send(CredOp::Delete { epoch: 2 }).unwrap();
            drop(tx);
            // Drop a pending delete just as the shutdown timeout would.
            let done = process_credential_ops(
                rx,
                || 2,
                &mut backend,
                Some(&path),
                |result| errors.push(result.unwrap_err()),
            )
            .now_or_never();
            assert_eq!(done.is_none(), stalled);
            assert_eq!(backend.store.as_deref(), Some("user_a"));
            assert!(!autologin_allowed(&path));
        }
        for locked in [true, false] {
            backend.locked = locked;
            let (tx, rx) = unbounded();
            tx.unbounded_send(CredOp::Write {
                epoch: 3,
                arl: "user_b".into(),
            })
            .unwrap();
            drop(tx);
            block_on(process_credential_ops(
                rx,
                || 3,
                &mut backend,
                Some(&path),
                |result| {
                    if let Err(err) = result {
                        errors.push(err);
                    }
                },
            ));
            assert_eq!(autologin_allowed(&path), !locked);
        }
        assert_eq!(backend.store.as_deref(), Some("user_b"));
        assert_eq!(errors, ["locked", "locked"]);
    }
}
