// The page. Its links are relative ("style.css", not "/style.css"), so that it also works through
// SimF's address for it.
const char PAGE[] = R"html(<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Room</title>
<link rel="stylesheet" href="style.css">
<script src="script.js" defer></script>
</head>
<body>
<main>
  <section class="room">
    <div class="ring" id="ring">
      <p class="now"><output id="temperature">–</output><span>°C</span></p>
      <p class="air"><output id="humidity">–</output> % humidity<br><output id="lux">–</output> lux</p>
    </div>
    <p id="said" role="status">Asking the board…</p>
  </section>

  <form class="controls" onsubmit="return false">
    <label class="toggle">Lights <input type="checkbox" role="switch" id="lamp"></label>
    <label>Colour <input type="color" id="color" value="#ffa040"></label>
    <label>Brightness <output for="level" id="levelIs"></output>
      <input type="range" id="level" min="5" max="100"></label>
    <label>Blind <output for="blind" id="blindIs"></output>
      <input type="range" id="blind" min="0" max="100"></label>
    <label class="toggle">Automatic <input type="checkbox" role="switch" id="automatic"></label>
    <p class="hint">Lights on below 20 lux, blind closed above 28 °C.</p>
  </form>

  <figure>
    <figcaption>Temperature, °C <output id="temperatureAt"></output></figcaption>
    <svg id="temperatureChart" viewBox="0 0 600 150" role="img" aria-label="Temperature over the last two minutes"></svg>
  </figure>
  <figure>
    <figcaption>Light, lux <output id="luxAt"></output></figcaption>
    <svg id="luxChart" viewBox="0 0 600 150" role="img" aria-label="Light over the last two minutes"></svg>
  </figure>
</main>
</body>
</html>
)html";
