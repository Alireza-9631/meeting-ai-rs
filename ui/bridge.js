"use strict";
// The page was written for the Python app (pywebview: window.pywebview.api.x()).
// In the Rust app every call goes through one Tauri command, `call`, and
// the engine accepts only its own command names.
(() => {
  const invoke = window.__TAURI__.core.invoke;
  window.pywebview = {
    api: new Proxy({}, {
      get: (_, name) => name === "then" ? undefined
        : (...args) => invoke("call", { name: String(name), args }),
    }),
  };
})();
