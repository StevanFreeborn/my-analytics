document.addEventListener("submit", function (event) {
  var form = event.target;
  if (!form || !form.dataset || !form.dataset.confirm) {
    return;
  }
  if (!window.confirm(form.dataset.confirm)) {
    event.preventDefault();
  }
});
