/*
 * zerohead push handlers. The generated service worker imports this file (workbox importScripts).
 *
 * The server sends the Declarative Web Push shape for alerts:
 *   {"web_push": 8030, "notification": {"title", "body", "navigate"}}
 * `navigate` is a path inside the app. Browsers that understand the shape show the notification
 * and open `navigate` themselves; they attach it to the push event as `event.notification`, and
 * this file then does nothing so it is never shown twice. Every other browser gets a notification
 * from here, and a tap focuses (or opens) the app and goes to the same path.
 *
 * The live notification is a plain payload, so this file can replace it and close it:
 *   {"live": true, "tag": "live:<company>", "silent": true, "renotify": false, "notification": {...}}
 *   {"live": true, "tag": "live:<company>", "close": true}
 */
(function () {
  "use strict";

  var DECLARATIVE_MAGIC = 8030;
  var FALLBACK_TITLE = "zerohead";
  var FALLBACK_BODY = "Something needs your attention.";
  var MAX_TEXT = 200;

  function clip(value, fallback) {
    if (typeof value !== "string") return fallback;
    var text = value.replace(/[\u0000-\u001f\u007f]/g, " ").trim();
    if (!text) return fallback;
    return text.length > MAX_TEXT ? text.slice(0, MAX_TEXT - 1) + "…" : text;
  }

  // The live body is several short lines. Newlines stay; other controls become spaces.
  var MAX_LIVE = 600;
  function clipLive(value, fallback) {
    if (typeof value !== "string") return fallback;
    var text = value.replace(/[\u0000-\u0009\u000b-\u001f\u007f]/g, " ").trim();
    if (!text) return fallback;
    return text.length > MAX_LIVE ? text.slice(0, MAX_LIVE - 1) + "…" : text;
  }

  var LIVE_TAG = /^live:[0-9a-f-]{8,80}$/i;

  function handleLive(message) {
    var tag = typeof message.tag === "string" ? message.tag : "";
    if (!LIVE_TAG.test(tag)) return Promise.resolve();
    if (message.close === true) {
      return self.registration.getNotifications({ tag: tag }).then(function (list) {
        for (var i = 0; i < list.length; i += 1) list[i].close();
      });
    }
    var shape = message.notification || {};
    return self.registration.showNotification(clip(shape.title, FALLBACK_TITLE), {
      body: clipLive(shape.body, FALLBACK_BODY),
      icon: "/icons/icon-192.png",
      tag: tag,
      silent: true,
      renotify: false,
      data: { navigate: safePath(shape.navigate) },
    });
  }

  // The service's own addresses, which a notification must never open: the page for approving a
  // computer's code, the health check, the service's API and account routes, the key address.
  var SERVICE_PATH = /^\/(device|health|v1|api|\.well-known)(\/|$)/i;

  // Only a path inside this app is ever opened: no other origin, no scheme, no protocol-relative
  // URL, and none of the service's own addresses (checked after the browser's own reading of dots
  // and percent escapes, so `/a/../device` and `/%64evice` are caught too).
  function safePath(value) {
    if (typeof value !== "string") return "/";
    if (value.charAt(0) !== "/" || value.charAt(1) === "/" || value.indexOf("\\") !== -1) {
      return "/";
    }
    if (/[\u0000-\u001f\u007f]/.test(value)) return "/";
    try {
      var resolved = new URL(value, self.location.origin);
      if (resolved.origin !== self.location.origin) return "/";
      if (SERVICE_PATH.test(decodeURIComponent(resolved.pathname))) return "/";
    } catch (_error) {
      return "/";
    }
    return value;
  }

  function readMessage(event) {
    try {
      return event.data ? event.data.json() : null;
    } catch (_error) {
      return null;
    }
  }

  self.addEventListener("push", function (event) {
    if (event.notification) return; // the browser already shows the declarative notification

    var message = readMessage(event);
    if (message && message.live === true) {
      event.waitUntil(handleLive(message));
      return;
    }
    var shape =
      message && message.web_push === DECLARATIVE_MAGIC && message.notification
        ? message.notification
        : {};
    var navigate = safePath(shape.navigate);

    event.waitUntil(
      self.registration.showNotification(clip(shape.title, FALLBACK_TITLE), {
        body: clip(shape.body, FALLBACK_BODY),
        icon: "/icons/icon-192.png",
        data: { navigate: navigate },
      }),
    );
  });

  self.addEventListener("notificationclick", function (event) {
    event.notification.close();
    var data = event.notification.data;
    var url = safePath(data && data.navigate);

    event.waitUntil(
      (async function () {
        var windows = await self.clients.matchAll({
          type: "window",
          includeUncontrolled: true,
        });
        for (var i = 0; i < windows.length; i += 1) {
          var client = windows[i];
          try {
            await client.focus();
            client.postMessage({ type: "zerohead:navigate", url: url });
            return;
          } catch (_error) {
            // try the next window
          }
        }
        await self.clients.openWindow(url);
      })(),
    );
  });
})();
