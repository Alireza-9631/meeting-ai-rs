"use strict";
// M0: the Python app's page, unchanged, talking to Rust (Tauri) instead of
// Python (pywebview). Every call becomes invoke(name, { args: [...] }).
(() => {
  const invoke = window.__TAURI__.core.invoke;
  window.pywebview = {
    api: new Proxy({}, {
      get: (_, name) => name === "then" ? undefined
        : (...args) => invoke(String(name), { args }),
    }),
  };
})();
