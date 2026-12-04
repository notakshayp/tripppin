function meter(name, text) {
  var n = Math.max(0, Math.min(100, parseInt(text, 10) || 0));
  var bar = document.getElementById(name + "-b");
  document.getElementById(name + "-v").textContent = n + "%";
  bar.style.width = n + "%";
  bar.parentNode.className = "bar" + (n > 90 ? " bad" : n > 75 ? " warn" : "");
}
tripppin.on("cpu", function (t) { meter("cpu", t); });
tripppin.on("mem", function (t) { meter("mem", t); });
tripppin.on("model", function (t) {
  var m = document.getElementById("model");
  m.textContent = t.trim();
  m.className = "mono end " + (t.trim() === "READY" ? "ok" : "muted");
});
