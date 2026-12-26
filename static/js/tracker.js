(function () {
  'use strict';

  // Respect Do Not Track and Global Privacy Control
  if (navigator.doNotTrack === '1' || window.doNotTrack === '1' || navigator.globalPrivacyControl) {
    return;
  }

  // Per-browser opt-out via ?ma_ignore=true/false and localStorage
  try {
    var maParams = new URLSearchParams(window.location.search);
    if (maParams.get('ma_ignore') === 'true') {
      localStorage.setItem('ma_ignore', 'true');
    } else if (maParams.get('ma_ignore') === 'false') {
      localStorage.removeItem('ma_ignore');
    }
    if (localStorage.getItem('ma_ignore') === 'true') {
      return;
    }
  } catch (e) {}

  var scriptEl = document.currentScript;
  var siteId = scriptEl && scriptEl.getAttribute('data-site');
  var baseUrl = scriptEl ? new URL(scriptEl.src).origin : '';
  var endpoint = baseUrl + '/api';

  var currentPageId = null;
  var pageStartTime = Date.now();
  var activeTime = 0;
  var pageVisible = !document.hidden;
  var maxScrollDepth = 0;
  var exitHandlerAdded = false;

  function post(url, data) {
    return fetch(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(data),
      keepalive: true,
    });
  }

  function getTimezone() {
    try {
      return Intl.DateTimeFormat().resolvedOptions().timeZone;
    } catch (e) {
      return undefined;
    }
  }

  function getUTMParams() {
    var params = new URLSearchParams(window.location.search);
    var keys = ['utm_source', 'utm_medium', 'utm_campaign', 'utm_content', 'utm_term'];
    var out = {};
    keys.forEach(function (k) {
      var v = params.get(k);
      if (v) out[k] = v;
    });
    return out;
  }

  var scrollTicking = false;
  function updateScrollDepth() {
    if (scrollTicking) return;
    scrollTicking = true;
    var run = function () {
      scrollTicking = false;
      var docHeight = Math.max(
        document.body.scrollHeight,
        document.documentElement.scrollHeight
      ) - window.innerHeight;
      if (docHeight <= 0) {
        maxScrollDepth = 100;
        return;
      }
      var pct = Math.min(100, Math.round((window.scrollY / docHeight) * 100));
      if (pct > maxScrollDepth) maxScrollDepth = pct;
    };
    if (window.requestAnimationFrame) {
      window.requestAnimationFrame(run);
    } else {
      run();
    }
  }

  function onVisibilityChange() {
    if (document.hidden) {
      if (pageVisible) {
        activeTime += Date.now() - pageStartTime;
        pageVisible = false;
      }
      sendExitUpdate();
    } else {
      pageStartTime = Date.now();
      pageVisible = true;
    }
  }

  function sendExitUpdate() {
    if (!currentPageId) return;
    if (pageVisible) {
      activeTime += Date.now() - pageStartTime;
      pageStartTime = Date.now();
    }
    var payload = JSON.stringify({
      id: currentPageId,
      duration_ms: activeTime,
      scroll_depth: maxScrollDepth,
    });
    if (navigator.sendBeacon) {
      navigator.sendBeacon(
        endpoint + '/pageview/update',
        new Blob([payload], { type: 'application/json' })
      );
    } else {
      post(endpoint + '/pageview/update', JSON.parse(payload)).catch(function () {});
    }
  }

  function sendPageview() {
    var payload = Object.assign(
      {
        url: window.location.href,
        referrer: document.referrer || undefined,
        timezone: getTimezone(),
        screen_width: window.screen.width,
        screen_height: window.screen.height,
      },
      getUTMParams()
    );
    if (siteId) payload.site_id = siteId;

    activeTime = 0;
    maxScrollDepth = 0;
    pageStartTime = Date.now();
    pageVisible = !document.hidden;

    post(endpoint + '/pageview', payload)
      .then(function (res) { return res.json(); })
      .then(function (data) { currentPageId = data.id || null; })
      .catch(function () {});
  }

  function sendEvent(eventName, metadata) {
    var payload = {
      event_name: eventName,
      url: window.location.href,
      referrer: document.referrer || undefined,
    };
    if (siteId) payload.site_id = siteId;
    if (metadata && Object.keys(metadata).length > 0) payload.metadata = metadata;
    post(endpoint + '/event', payload).catch(function () {});
  }

  var FILE_EXTENSIONS = /\.(pdf|zip|docx?|xlsx?|pptx?|csv|mp4|mp3|exe|dmg|pkg|deb|rpm)$/i;

  document.addEventListener('click', function (e) {
    var customEl = e.target.closest('[data-ma-event]');
    if (customEl) {
      var name = customEl.getAttribute('data-ma-event');
      var meta = {};
      for (var i = 0; i < customEl.attributes.length; i++) {
        var attr = customEl.attributes[i];
        if (attr.name.startsWith('data-ma-') && attr.name !== 'data-ma-event') {
          meta[attr.name.replace('data-ma-', '')] = attr.value;
        }
      }
      sendEvent(name, meta);
    }

    var link = e.target.closest('a');
    if (!link || !link.href) return;
    if (link.href.startsWith('mailto:')) {
      sendEvent('mailto_click', { email: link.href.replace('mailto:', '').split('?')[0] });
    } else {
      try {
        var u = new URL(link.href, window.location.href);
        if (FILE_EXTENSIONS.test(u.pathname)) {
          sendEvent('file_download', { file: link.href });
        } else if (u.hostname !== window.location.hostname) {
          sendEvent('outbound_click', { url: link.href });
        }
      } catch (err) {}
    }
  });

  window.ma = function (eventName, metadata) {
    sendEvent(eventName, metadata || {});
  };

  function wrapHistory(method) {
    var orig = history[method];
    return function () {
      var res = orig.apply(this, arguments);
      window.dispatchEvent(new Event('ma:navigate'));
      return res;
    };
  }
  history.pushState = wrapHistory('pushState');
  history.replaceState = wrapHistory('replaceState');
  window.addEventListener('popstate', function () {
    window.dispatchEvent(new Event('ma:navigate'));
  });
  window.addEventListener('ma:navigate', function () {
    sendExitUpdate();
    sendPageview();
  });

  if (!exitHandlerAdded) {
    exitHandlerAdded = true;
    document.addEventListener('visibilitychange', onVisibilityChange);
    window.addEventListener('pagehide', sendExitUpdate);
    window.addEventListener('beforeunload', sendExitUpdate);
    window.addEventListener('scroll', updateScrollDepth, { passive: true });
  }

  sendPageview();
})();
