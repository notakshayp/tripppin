# Widgets on the Tripppin desktop

Start with the one thing someone needs at a glance. A battery widget might show **74%** above “2 h 15 min remaining”. Add a chart only when its history helps. A clock can stand alone on the desktop.

- Let the host render the outer surface. Give custom widgets one short heading when the content needs context. Keep content flat and leave 8–12 pixels between related elements. Avoid nested cards, extra frames and shadows.
- Use native input, button and select nodes. The host draws the writing line, hover feedback and selection. Leave their backgrounds clear so those cues remain visible in both themes.
- Use the host’s Inter face and sentence case. Reserve mono for code. Keep labels short and use one prominent metric with a unit.
- Choose semantic tones. Use text for values, muted for context, signal for emphasis and warn or bad for problems. Respect the chosen accent and both themes.
- Keep the last useful reading visible during refresh. Reserve space for long values, units and errors. Check a small size before offering a large layout.
- Prefer declarative nodes and built-in sources. Only request permissions the data requires. Trigger actions through the supported widget API.
- Use widget_create for a new widget and widget_update for changes. Inspect the returned preview and errors before reporting success.

New widget in Settings opens Ask with the widgets skill loaded on the first request. Prefer the built-in time, battery, memory and disk sources. Keep commands finite and let the host schedule refreshes. Inspect the preview once and limit corrections to two attempts. Stop and explain any remaining error.

## Example

A compact reading with a charge indicator can use this UI subtree. The widget supplies the built-in battery source named battery.

```json
{"type":"col","gap":10,"children":[
  {"type":"metric","label":"Battery","value":"$battery.percent","unit":"%"},
  {"type":"cells","count":10,"value":"$battery.percent","max":100}
]}
```

Script widgets run in QuickJS without browser or Node APIs. Read declared sources in render(state, data). Avoid DOMParser, require and timers. Use the built-in open action for links and restrict destinations to expected HTTPS origins. Test with real data, missing data and a second refresh.
