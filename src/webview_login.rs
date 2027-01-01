use anyhow::Result;
use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};
use tao::{
    dpi::LogicalSize,
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};
use wry::{NewWindowResponse, PageLoadEvent, WebViewBuilder};

pub const LOGIN_URL: &str = "https://www.deezer.com/login";

fn webview_arl(value: &str) -> Option<&str> {
    let value = value.trim();
    (value.len() >= 64 && !value.contains(['\r', '\n'])).then_some(value)
}

pub fn login_result(
    success: bool,
    output: &str,
    stderr: &str,
) -> Result<Option<String>, &'static str> {
    if success {
        if output.is_empty() {
            return Ok(None);
        }
        if let Some(arl) = output.strip_prefix("DEEZER_ARL:").and_then(webview_arl) {
            return Ok(Some(arl.to_owned()));
        }
    }
    if stderr.contains("Update the WebView2 Runtime") {
        return Err(
            "Update WebView2 Runtime (version 102 or newer required) or sign in with an ARL token.",
        );
    }
    Err("Deezer login window error. Check your WebView installation.")
}

fn login_popup_host(url: &str) -> Option<&str> {
    let (host, _) = url.strip_prefix("https://")?.split_once('/')?;
    match host {
        "appleid.apple.com" | "accounts.google.com" | "www.facebook.com" | "account.deezer.com" => {
            Some(host)
        }
        _ => None,
    }
}

/// Keep the incognito login window in its own process.
pub fn run_webview_login_child(smoke_test: bool) -> Result<()> {
    anyhow::ensure!(
        smoke_test || !std::io::stdout().is_terminal(),
        "Launch the login window from the app"
    );
    let event_loop = EventLoop::new();

    let window = WindowBuilder::new()
        .with_title("Sign in to Deezer — closes automatically after sign-in")
        .with_inner_size(LogicalSize::new(820.0, 700.0))
        .build(&event_loop)?;

    #[cfg(windows)]
    let mut context = {
        // Older runtimes silently ignore the InPrivate option.
        let version = wry::webview_version()?;
        let major = version
            .split('.')
            .next()
            .unwrap_or_default()
            .parse::<u32>()?;
        anyhow::ensure!(major >= 102, "Update the WebView2 Runtime");
        let dir = dirs::data_local_dir()
            .ok_or_else(|| anyhow::anyhow!("Missing local app data directory"))?
            .join("deezer-gpui/WebView2");
        std::fs::create_dir_all(&dir)?;
        wry::WebContext::new(Some(dir))
    };
    #[cfg(windows)]
    let builder = WebViewBuilder::new_with_web_context(&mut context);
    #[cfg(not(windows))]
    let builder = WebViewBuilder::new();
    let builder = builder.with_incognito(true);
    let builder = if smoke_test {
        let proxy = event_loop.create_proxy();
        builder
            .with_on_page_load_handler(move |event, url| {
                if matches!(event, PageLoadEvent::Finished) && url == "about:blank" {
                    let _ = proxy.send_event(());
                }
            })
            .with_url("about:blank")
    } else {
        builder.with_url(LOGIN_URL)
    };
    #[cfg(target_os = "linux")]
    let webview = {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        use webkit2gtk::WebViewExt;
        use wry::WebViewBuilderExtUnix;
        let container = window
            .default_vbox()
            .ok_or_else(|| anyhow::anyhow!("Missing GTK container"))?;
        let parent = window.gtk_window().clone();
        builder
            .with_new_window_req_handler(move |url, features| {
                let Some(host) = login_popup_host(&url) else {
                    return NewWindowResponse::Deny;
                };
                // Share the private session and opener without exposing the OAuth URL in the title.
                let webview = webkit2gtk::WebView::with_related_view(&features.opener.webview);
                let popup = gtk::Window::builder()
                    .transient_for(&parent)
                    .destroy_with_parent(true)
                    .title(host)
                    .default_width(560)
                    .default_height(700)
                    .child(&webview)
                    .build();
                popup.show_all();
                let popup = popup.downgrade();
                webview.connect_close(move |_| {
                    if let Some(popup) = popup.upgrade() {
                        popup.close();
                    }
                });
                NewWindowResponse::Create { webview }
            })
            .build_gtk(container)?
    };
    #[cfg(not(target_os = "linux"))]
    let webview = builder
        .with_new_window_req_handler(|url, _| {
            if login_popup_host(&url).is_some() {
                NewWindowResponse::Allow
            } else {
                NewWindowResponse::Deny
            }
        })
        .build(&window)?;

    let interval = if smoke_test {
        Duration::from_secs(15)
    } else {
        Duration::from_millis(750)
    };
    event_loop.run(move |event, _, control_flow| match event {
        Event::NewEvents(StartCause::Init) => {
            *control_flow = ControlFlow::WaitUntil(Instant::now() + interval);
        }
        Event::UserEvent(()) => {
            println!("WEBVIEW_SMOKE_TEST_OK");
            *control_flow = ControlFlow::Exit;
        }
        Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } => {
            *control_flow = ControlFlow::ExitWithCode(i32::from(smoke_test));
        }
        Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
            if smoke_test {
                eprintln!("WebView timed out loading about:blank");
                *control_flow = ControlFlow::ExitWithCode(1);
                return;
            }
            let Ok(cookies) = webview.cookies_for_url("https://www.deezer.com") else {
                *control_flow = ControlFlow::ExitWithCode(1);
                return;
            };
            *control_flow = ControlFlow::WaitUntil(Instant::now() + interval);
            for cookie in cookies {
                if cookie.name() == "arl"
                    && let Some(val) = webview_arl(cookie.value())
                {
                    let mut pipe = std::io::stdout().lock();
                    let sent = writeln!(pipe, "DEEZER_ARL:{val}").and_then(|_| pipe.flush());
                    *control_flow = ControlFlow::ExitWithCode(i32::from(sent.is_err()));
                    return;
                }
            }
        }
        _ => {}
    });
}

#[test]
fn only_a_successful_child_can_complete_or_cancel_login() {
    let sample = "x".repeat(64);
    let reply = format!("DEEZER_ARL:{sample}\r\n");
    assert_eq!(login_result(true, &reply, ""), Ok(Some(sample)));
    assert_eq!(login_result(true, "", ""), Ok(None));
    assert!(login_result(false, "", "").is_err());
    assert!(login_result(false, &reply, "").is_err());
    assert!(
        login_result(
            false,
            "",
            "WebView login error: Update the WebView2 Runtime"
        )
        .unwrap_err()
        .contains("WebView2 Runtime")
    );
    assert!(login_result(true, "DEEZER_ARL:short\n", "").is_err());
    assert!(login_result(true, &reply.repeat(2), "").is_err());
}

#[test]
fn login_popups_only_open_for_expected_https_hosts() {
    for host in [
        "appleid.apple.com",
        "accounts.google.com",
        "www.facebook.com",
        "account.deezer.com",
    ] {
        assert_eq!(
            login_popup_host(&format!("https://{host}/login?state=test")),
            Some(host)
        );
    }
    for url in [
        "http://appleid.apple.com/",
        "https://appleid.apple.com.example.org/",
        "https://appleid.apple.com@example.org/",
        "about:blank",
    ] {
        assert_eq!(login_popup_host(url), None);
    }
}
