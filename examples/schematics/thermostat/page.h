// The page. Its links are relative ("style.css", not "/style.css"), so that it also works through
// SimF's address for it.
const char PAGE[] = R"html(<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Thermostat</title>
<link rel="stylesheet" href="style.css">
<script src="script.js" defer></script>
</head>
<body>
<main>
  <p class="now"><output id="temperature">–</output> °C</p>
  <p id="said" role="status">Asking the board…</p>

  <div class="scale" id="scale">
    <div class="mercury" id="mercury"></div>
    <label for="target">Target <output for="target" id="targetIs">–</output> °C</label>
    <input type="range" id="target" min="5" max="35" step="0.5">
    <div class="marks" id="marks" aria-hidden="true"></div>
  </div>
  <div class="steps">
    <button id="colder" type="button">Colder</button>
    <button id="warmer" type="button">Warmer</button>
  </div>

  <figure>
    <figcaption>
      <span class="key room">Room</span> <span class="key wanted">Target</span> <span class="key heat">Heater on</span>
      <output id="chartAt"></output>
    </figcaption>
    <svg id="chart" viewBox="0 0 640 220" role="img" aria-label="The room's temperature and the target over the last two minutes"></svg>
  </figure>
</main>
</body>
</html>
)html";
