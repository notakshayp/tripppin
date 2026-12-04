async function load() {
  try {
    var text = await tripppin.fetch("https://wttr.in/?format=%t|%C+%l");
    var lines = text.trim().split("|");
    document.getElementById("t").textContent = (lines[0] || "--").replace("+", "");
    document.getElementById("c").textContent = (lines[1] || "").toUpperCase();
  } catch (e) {
    document.getElementById("c").textContent = "OFFLINE";
  }
}
load();
tripppin.on("tick", load);
