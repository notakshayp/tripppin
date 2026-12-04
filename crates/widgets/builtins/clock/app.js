function tick() {
  var n = new Date();
  var p = function (v) { return String(v).padStart(2, "0"); };
  document.getElementById("t").textContent = p(n.getHours()) + ":" + p(n.getMinutes());
  document.getElementById("d").textContent =
    n.toLocaleDateString("en-GB", { weekday: "short", day: "2-digit", month: "short" }).replace(",", "").toUpperCase();
}
tick();
setInterval(tick, 5000);
