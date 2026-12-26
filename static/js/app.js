document.addEventListener("submit", function (event) {
  var form = event.target;
  if (!form || !form.dataset || !form.dataset.confirm) {
    return;
  }
  if (!window.confirm(form.dataset.confirm)) {
    event.preventDefault();
  }
});

document.addEventListener("change", function (event) {
  var el = event.target;
  if (el && el.dataset && el.dataset.autoSubmit === "true" && el.form) {
    el.form.submit();
  }
});

function renderTrendChart() {
  var canvas = document.getElementById("trendChart");
  if (!canvas || typeof Chart === "undefined") {
    return;
  }
  var raw = canvas.dataset.timeseries;
  if (!raw) {
    return;
  }
  var tsData;
  try {
    tsData = JSON.parse(raw);
  } catch (e) {
    return;
  }
  var labels = tsData.map(function (d) { return d.date; });
  var visitors = tsData.map(function (d) { return d.visitors; });
  var pageviews = tsData.map(function (d) { return d.pageviews; });
  var dark = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
  var primary = dark ? "#ededec" : "#141413";
  var secondary = dark ? "#8f8f8a" : "#6b6b66";
  var existing = Chart.getChart("trendChart");
  if (existing) {
    existing.destroy();
  }
  new Chart(canvas.getContext("2d"), {
    type: "line",
    data: {
      labels: labels,
      datasets: [
        { label: "Visitors", data: visitors, borderColor: primary, backgroundColor: "transparent", borderWidth: 2, tension: 0.25, pointRadius: 2 },
        { label: "Pageviews", data: pageviews, borderColor: secondary, backgroundColor: "transparent", borderWidth: 1.5, borderDash: [4, 4], tension: 0.25, pointRadius: 2 }
      ]
    },
    options: {
      responsive: true,
      maintainAspectRatio: false,
      scales: {
        x: { grid: { display: false } },
        y: { beginAtZero: true, grid: { display: false } }
      }
    }
  });
}

document.addEventListener("DOMContentLoaded", renderTrendChart);
document.addEventListener("htmx:afterSwap", renderTrendChart);
