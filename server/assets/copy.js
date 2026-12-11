// Copy buttons: a button with data-copy puts those words on the clipboard, then shows a tick.
// Without this script the buttons stay hidden and nothing else changes.
(function () {
  // The clipboard API needs HTTPS or localhost. Over plain HTTP the older way still works.
  function older(words) {
    var box = document.createElement("textarea");
    box.value = words;
    box.readOnly = true;
    box.style.cssText = "position:fixed;top:0;left:0;opacity:0";
    document.body.appendChild(box);
    box.select();
    var ok = false;
    try { ok = document.execCommand("copy"); } catch (e) {}
    box.remove();
    return ok;
  }
  function show(button, ok) {
    button.classList.add(ok ? "done" : "failed");
    setTimeout(function () { button.classList.remove("done", "failed"); }, 1200);
  }
  document.querySelectorAll("button[data-copy]").forEach(function (button) {
    button.hidden = false;
    button.addEventListener("click", function () {
      var words = button.dataset.copy;
      if (navigator.clipboard && window.isSecureContext) {
        navigator.clipboard.writeText(words).then(
          function () { show(button, true); },
          function () { show(button, older(words)); }
        );
      } else {
        show(button, older(words));
      }
    });
  });
})();
