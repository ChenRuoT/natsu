//! On-demand in-page DOM Element Picker injection script and message parser.
//!
//! The picker script is injected ONLY when the user explicitly toggles Element
//! Picker mode and removes its overlay DOM nodes and event listeners immediately
//! when deactivated or when Escape is pressed.
use crate::browser::state::{ElementBounds, PickedElement};
use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg_attr(windows, allow(dead_code))]
static PICK_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// JavaScript injected on demand when Element Picker mode is toggled ON.
pub(crate) const PICKER_ACTIVATE_JS: &str = r##"(function () {
  if (window.__natsuElementPicker && window.__natsuElementPicker.active) {
    return;
  }
  function post(payload) {
    var json = JSON.stringify(payload);
    try {
      if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.natsuPicker) {
        window.webkit.messageHandlers.natsuPicker.postMessage(json);
        return;
      }
    } catch (_) {}
    try {
      if (window.chrome && window.chrome.webview && window.chrome.webview.postMessage) {
        window.chrome.webview.postMessage(json);
        return;
      }
    } catch (_) {}
  }

  function cssEscape(value) {
    if (window.CSS && typeof window.CSS.escape === "function") {
      return window.CSS.escape(value);
    }
    return String(value).replace(/([^\w-])/g, "\\$1");
  }

  function buildSelector(el) {
    if (!el || el.nodeType !== 1) return "";
    if (el.id) {
      var byId = "#" + cssEscape(el.id);
      try {
        if (document.querySelectorAll(byId).length === 1) return byId;
      } catch (_) {}
    }
    var parts = [];
    var node = el;
    while (node && node.nodeType === 1 && parts.length < 5) {
      var tag = node.tagName.toLowerCase();
      var part = tag;
      if (node.id) {
        part = "#" + cssEscape(node.id);
        parts.unshift(part);
        break;
      }
      if (node.classList && node.classList.length > 0) {
        var classes = [];
        for (var i = 0; i < node.classList.length && classes.length < 2; i++) {
          var cls = node.classList[i];
          if (cls && !cls.startsWith("__natsu")) {
            classes.push("." + cssEscape(cls));
          }
        }
        if (classes.length > 0) part += classes.join("");
      }
      var parent = node.parentElement;
      if (parent) {
        var siblings = parent.children;
        var sameTag = 0;
        var index = 0;
        for (var j = 0; j < siblings.length; j++) {
          if (siblings[j].tagName === node.tagName) {
            sameTag++;
            if (siblings[j] === node) index = sameTag;
          }
        }
        if (sameTag > 1) {
          part += ":nth-of-type(" + index + ")";
        }
      }
      parts.unshift(part);
      var candidate = parts.join(" > ");
      try {
        if (document.querySelectorAll(candidate).length === 1) {
          return candidate;
        }
      } catch (_) {}
      node = parent;
    }
    return parts.join(" > ");
  }

  var overlay = document.createElement("div");
  overlay.id = "__natsu_picker_overlay__";
  overlay.setAttribute("style", [
    "position:fixed",
    "pointer-events:none",
    "z-index:2147483647",
    "border:2px solid #38bdf8",
    "background:rgba(56,189,248,0.14)",
    "border-radius:4px",
    "box-sizing:border-box",
    "display:none",
    "transition:all 40ms ease-out"
  ].join(";"));

  var label = document.createElement("div");
  label.id = "__natsu_picker_label__";
  label.setAttribute("style", [
    "position:fixed",
    "pointer-events:none",
    "z-index:2147483647",
    "background:#0f172a",
    "color:#f8fafc",
    "font:11px/1.35 ui-monospace,SFMono-Regular,Menlo,monospace",
    "padding:2px 6px",
    "border-radius:4px",
    "border:1px solid rgba(56,189,248,0.5)",
    "max-width:320px",
    "white-space:nowrap",
    "overflow:hidden",
    "text-overflow:ellipsis",
    "display:none"
  ].join(";"));

  (document.body || document.documentElement).appendChild(overlay);
  (document.body || document.documentElement).appendChild(label);

  var prevCursor = document.documentElement.style.cursor;
  document.documentElement.style.cursor = "crosshair";

  function isOverlay(el) {
    return !el || el === overlay || el === label || el.id === "__natsu_picker_overlay__" || el.id === "__natsu_picker_label__";
  }

  function highlight(el) {
    if (isOverlay(el) || el.nodeType !== 1) {
      overlay.style.display = "none";
      label.style.display = "none";
      return;
    }
    var rect = el.getBoundingClientRect();
    overlay.style.display = "block";
    overlay.style.left = rect.left + "px";
    overlay.style.top = rect.top + "px";
    overlay.style.width = Math.max(0, rect.width) + "px";
    overlay.style.height = Math.max(0, rect.height) + "px";

    var sel = buildSelector(el);
    label.textContent = sel + " (" + Math.round(rect.width) + "x" + Math.round(rect.height) + ")";
    label.style.display = "block";
    var top = rect.top >= 24 ? rect.top - 22 : rect.bottom + 4;
    label.style.left = Math.max(4, Math.min(rect.left, window.innerWidth - 200)) + "px";
    label.style.top = Math.max(4, Math.min(top, window.innerHeight - 24)) + "px";
  }

  function onMouseMove(e) {
    highlight(e.target);
  }

  function onClick(e) {
    if (isOverlay(e.target)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    var el = e.target;
    var rect = el.getBoundingClientRect();
    var rawText = (el.innerText || el.textContent || "").replace(/\s+/g, " ").trim();
    if (rawText.length > 160) {
      rawText = rawText.slice(0, 157) + "...";
    }
    post({
      type: "picked",
      url: String(window.location.href || ""),
      tag: String(el.tagName || "").toLowerCase(),
      selector: buildSelector(el),
      text: rawText,
      bbox: {
        x: Math.round(rect.left),
        y: Math.round(rect.top),
        width: Math.round(rect.width),
        height: Math.round(rect.height)
      }
    });
  }

  function cleanup() {
    window.removeEventListener("mousemove", onMouseMove, true);
    window.removeEventListener("click", onClick, true);
    window.removeEventListener("keydown", onKeyDown, true);
    if (overlay.parentNode) overlay.parentNode.removeChild(overlay);
    if (label.parentNode) label.parentNode.removeChild(label);
    document.documentElement.style.cursor = prevCursor;
    delete window.__natsuElementPicker;
  }

  function onKeyDown(e) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopImmediatePropagation();
      cleanup();
      post({ type: "exited" });
    }
  }

  window.addEventListener("mousemove", onMouseMove, true);
  window.addEventListener("click", onClick, true);
  window.addEventListener("keydown", onKeyDown, true);

  window.__natsuElementPicker = {
    active: true,
    cleanup: cleanup
  };
})();"##;

/// JavaScript injected when Element Picker mode is toggled OFF or when leaving the page.
pub(crate) const PICKER_DEACTIVATE_JS: &str = r#"(function () {
  if (window.__natsuElementPicker && typeof window.__natsuElementPicker.cleanup === "function") {
    window.__natsuElementPicker.cleanup();
  }
  var overlay = document.getElementById("__natsu_picker_overlay__");
  if (overlay && overlay.parentNode) overlay.parentNode.removeChild(overlay);
  var label = document.getElementById("__natsu_picker_label__");
  if (label && label.parentNode) label.parentNode.removeChild(label);
})();"#;

#[cfg_attr(windows, allow(dead_code))]
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PickerBridgeMessage {
    Picked(Box<PickedElement>),
    Exited,
}

#[cfg_attr(windows, allow(dead_code))]
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum RawPickerMessage {
    Picked {
        #[serde(default)]
        url: String,
        #[serde(default)]
        tag: String,
        #[serde(default)]
        selector: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        bbox: ElementBounds,
    },
    Exited,
}

/// Parses a JSON message posted from the injected Element Picker script.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn parse_picker_message(raw_json: &str) -> Option<PickerBridgeMessage> {
    let parsed: RawPickerMessage = serde_json::from_str(raw_json).ok()?;
    match parsed {
        RawPickerMessage::Picked {
            url,
            tag,
            selector,
            text,
            bbox,
        } => {
            let seq = PICK_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            Some(PickerBridgeMessage::Picked(Box::new(PickedElement {
                id: format!("dom-{seq}"),
                url,
                tag,
                selector,
                text,
                bbox,
                note: None,
                screenshot_path: None,
            })))
        }
        RawPickerMessage::Exited => Some(PickerBridgeMessage::Exited),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_picked_element_message() {
        let json = r##"{
            "type": "picked",
            "url": "http://localhost:3000/login",
            "tag": "button",
            "selector": "#submit-btn",
            "text": "Sign in",
            "bbox": { "x": 10, "y": 20, "width": 120, "height": 40 }
        }"##;
        let msg = parse_picker_message(json).expect("valid picker payload");
        match msg {
            PickerBridgeMessage::Picked(el) => {
                assert_eq!(el.url, "http://localhost:3000/login");
                assert_eq!(el.tag, "button");
                assert_eq!(el.selector, "#submit-btn");
                assert_eq!(el.text, "Sign in");
                assert_eq!(el.bbox.width, 120.0);
                assert_eq!(el.bbox.height, 40.0);
                assert!(el.id.starts_with("dom-"));
            }
            PickerBridgeMessage::Exited => panic!("expected Picked"),
        }
    }

    #[test]
    fn parses_exited_message_and_ignores_malformed_json() {
        assert_eq!(
            parse_picker_message(r#"{"type":"exited"}"#),
            Some(PickerBridgeMessage::Exited)
        );
        assert_eq!(parse_picker_message("not-json"), None);
        assert_eq!(parse_picker_message(r#"{"type":"unknown"}"#), None);
    }

    #[test]
    fn picker_scripts_clean_up_overlay_and_listeners() {
        assert!(PICKER_ACTIVATE_JS.contains("window.__natsuElementPicker"));
        assert!(PICKER_ACTIVATE_JS.contains("removeEventListener(\"mousemove\""));
        assert!(PICKER_ACTIVATE_JS.contains("removeEventListener(\"click\""));
        assert!(PICKER_ACTIVATE_JS.contains("removeEventListener(\"keydown\""));
        assert!(PICKER_DEACTIVATE_JS.contains("__natsuElementPicker.cleanup()"));
        assert!(PICKER_DEACTIVATE_JS.contains("__natsu_picker_overlay__"));
        assert!(PICKER_DEACTIVATE_JS.contains("__natsu_picker_label__"));
    }
}
