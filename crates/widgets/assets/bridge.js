/* window.tripppin: the only way a widget talks to the system. Everything goes through the host,
   which checks it against the widget's permissions (widget.json). */
(function () {
  "use strict";
  var pending = {}, next = 0, subs = {}, last = {};
  function post(o) {
    window.webkit.messageHandlers.trip.postMessage(JSON.stringify(o));
  }
  function call(kind, args) {
    return new Promise(function (resolve, reject) {
      var id = ++next;
      pending[id] = { resolve: resolve, reject: reject };
      var o = args || {};
      o.id = id;
      o.kind = kind;
      post(o);
    });
  }
  function fire(name, value) {
    (subs[name] || []).forEach(function (f) {
      try { f(value); } catch (e) { console.error(e); }
    });
  }
  window.tripppin = {
    /* Runs a command declared in permissions.commands; resolves to its stdout text. */
    run: function (name) { return call("run", { name: String(name) }); },
    /* GET a URL on a host declared in permissions.net; resolves to the response text. */
    fetch: function (url) { return call("fetch", { url: String(url) }); },
    /* Same, parsed as JSON. */
    json: function (url) { return call("fetch", { url: String(url) }).then(function (t) { return JSON.parse(t); }); },
    /* Opens an installed app by name, or an http(s) address in the browser. */
    open: function (target) { post({ kind: "open", target: String(target) }); },
    /* Shows a desktop notification. */
    notify: function (text) { post({ kind: "notify", text: String(text) }); },
    /* Output of a command that has every_secs ("name"), or the periodic "tick" (refresh_secs). */
    on: function (name, f) {
      (subs[name] = subs[name] || []).push(f);
      if (Object.prototype.hasOwnProperty.call(last, name)) { try { f(last[name]); } catch (e) { console.error(e); } }
    },
    theme: function () { return document.documentElement.dataset.theme; },
    /* Called by the host. */
    _reply: function (id, ok, value) {
      var p = pending[id];
      if (!p) return;
      delete pending[id];
      if (ok) p.resolve(value); else p.reject(new Error(value));
    },
    _push: function (name, value) { last[name] = value; fire(name, value); },
    _theme: function (t, sig, onSig) {
      var r = document.documentElement;
      r.dataset.theme = t;
      if (sig) r.style.setProperty("--signal", sig);
      if (onSig) r.style.setProperty("--on-signal", onSig);
      fire("theme", t);
    }
  };
})();
