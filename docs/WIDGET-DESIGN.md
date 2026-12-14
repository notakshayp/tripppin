# Widgets on the Tripppin desktop

Start with the one thing someone needs at a glance. A battery widget might show **74%** above “2 h 15 min remaining”. Add a chart only when its history helps. A clock can stand alone on the desktop.

- Let the host render the outer surface and title. Keep content flat and leave 8–12 pixels between related elements. Avoid nested cards, extra frames and shadows.
- Use the host’s Inter face and sentence case. Reserve mono for code. Keep labels short and use one prominent metric with a unit.
- Choose semantic tones. Use text for values, muted for context, signal for emphasis and warn or bad for problems. Respect the chosen accent and both themes.
- Keep the last useful reading visible during refresh. Reserve space for long values, units and errors. Check a small size before offering a large layout.
- Prefer declarative nodes and built-in sources. Only request permissions the data requires. Trigger actions through the supported widget API.
- Use widget_create for a new widget and widget_update for changes. Inspect the returned preview and errors before reporting success.

## Example

A compact reading with a single supporting bar can use this UI subtree. The widget supplies a numeric source named battery.

```json
{"type":"col","gap":10,"children":[
  {"type":"metric","label":"Battery","value":"$battery","unit":"%"},
  {"type":"bar","value":"$battery","max":100}
]}
```
