//! The page into a PDF file, by the window's own engine (WebView2). What is
//! printed is laid out by the page (`#paper` and `@media print`).

use std::path::Path;
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use tauri::webview::PlatformWebview;
use tauri::WebviewWindow;
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Environment6, ICoreWebView2_7};
use webview2_com::PrintToPdfCompletedHandler;
use windows_core::{Interface, HSTRING};

/// A long transcript takes a few seconds.
const LONGEST: Duration = Duration::from_secs(120);

pub fn pdf(window: &WebviewWindow, to: &Path) -> Result<()> {
    let (tx, rx) = channel();
    let to = HSTRING::from(to.as_os_str());
    window.with_webview(move |v| {
        // SAFETY: on the window's thread, as WebView2 asks; the interfaces
        // are counted references, kept by WebView2 while it prints.
        if let Err(e) = unsafe { start(&v, &to, tx.clone()) } {
            let _ = tx.send(Err(e.to_string()));
        }
    })?;
    match rx.recv_timeout(LONGEST) {
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => bail!("WebView2 did not write the file"),
        Ok(Err(e)) => Err(anyhow!(e)),
        Err(_) => bail!("WebView2 did not answer"),
    }
}

unsafe fn start(v: &PlatformWebview, to: &HSTRING, tx: Sender<Result<bool, String>>) -> windows_core::Result<()> {
    let settings = v.environment().cast::<ICoreWebView2Environment6>()?.CreatePrintSettings()?;
    // A4, in inches
    settings.SetPageWidth(8.27)?;
    settings.SetPageHeight(11.69)?;
    settings.SetMarginTop(0.7)?;
    settings.SetMarginBottom(0.7)?;
    settings.SetMarginLeft(0.75)?;
    settings.SetMarginRight(0.75)?;
    settings.SetShouldPrintBackgrounds(true)?;
    settings.SetShouldPrintHeaderAndFooter(false)?;
    let done = PrintToPdfCompletedHandler::create(Box::new(move |r, ok| {
        let _ = tx.send(r.map(|()| ok).map_err(|e| e.to_string()));
        Ok(())
    }));
    v.controller().CoreWebView2()?.cast::<ICoreWebView2_7>()?.PrintToPdf(to, &settings, &done)
}
