// Soul-SG V1-11-R-SG — Tauri 2 adapter exposing window.bitchordDesktop
// Preserves the existing Electron preload API contract so app/src UI pages work unchanged.
(function () {
  if (window.bitchordDesktop) return;

  function invoke(cmd, args) {
    if (window.__TAURI_INTERNALS__ && typeof window.__TAURI_INTERNALS__.invoke === 'function') {
      return window.__TAURI_INTERNALS__.invoke(cmd, args || {});
    }
    if (window.__TAURI__ && window.__TAURI__.core && typeof window.__TAURI__.core.invoke === 'function') {
      return window.__TAURI__.core.invoke(cmd, args || {});
    }
    return Promise.reject(new Error('Tauri invoke API unavailable'));
  }

  function listen(eventName, callback) {
    if (window.__TAURI__ && window.__TAURI__.event && typeof window.__TAURI__.event.listen === 'function') {
      let unlisten = null;
      let cancelled = false;
      window.__TAURI__.event.listen(eventName, function (ev) {
        callback(ev.payload);
      }).then(function (fn) {
        if (cancelled) fn();
        else unlisten = fn;
      });
      return function () {
        cancelled = true;
        if (unlisten) unlisten();
      };
    }
    return function () {};
  }

  window.bitchordDesktop = {
    platform: 'win32',
    edition: 'V1-11-R-SG',
    runtime: 'tauri-2',
    settings: {
      get: function () { return invoke('desktop_settings_get'); },
      set: function (change) { return invoke('desktop_settings_set', { change: change || {} }); },
    },
    paths: {
      root: function () { return invoke('app_get_root'); },
    },
    downloads: {
      save: async function (name, extension, bytes) {
        var view;
        if (bytes instanceof Uint8Array) view = bytes;
        else if (bytes instanceof ArrayBuffer) view = new Uint8Array(bytes);
        else if (ArrayBuffer.isView(bytes)) view = new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        else view = new Uint8Array(bytes || []);

        if (!view || view.byteLength === 0) {
          throw new Error('Cannot save empty audio buffer');
        }

        // Stream in 256 KiB base64 chunks to avoid multi-megabyte JSON integer arrays over IPC.
        var CHUNK_SIZE = 256 * 1024;
        var sid = await invoke('downloads_begin', { name: String(name || 'Track'), extension: String(extension || 'm4a') });
        try {
          for (var offset = 0; offset < view.byteLength; offset += CHUNK_SIZE) {
            var slice = view.subarray(offset, Math.min(offset + CHUNK_SIZE, view.byteLength));
            var bin = '';
            for (var i = 0; i < slice.length; i += 0x8000) {
              bin += String.fromCharCode.apply(null, slice.subarray(i, i + 0x8000));
            }
            await invoke('downloads_append_chunk', { sessionId: sid, chunkBase64: btoa(bin) });
          }
          return await invoke('downloads_commit', { sessionId: sid, expectedBytes: view.byteLength });
        } catch (err) {
          console.error('[downloads] save failed:', (err && err.message) ? err.message : String(err));
          void invoke('downloads_abort', { sessionId: sid }).catch(function () {});
          throw err;
        }
      },
      saveLyrics: function (name, extension, content) {
        return invoke('downloads_save_lyrics', { name: name, extension: extension, content: content });
      },
      readLyrics: function (path) { return invoke('downloads_read_lyrics', { path: path }); },
      saveAnimatedArt: function () { return Promise.resolve(null); },
      findAnimatedArt: function () { return Promise.resolve(null); },
      exists: function (path) { return invoke('downloads_exists', { path: path }); },
      list: function () { return invoke('downloads_list'); },
      remove: function (path) { return invoke('downloads_remove', { path: path }); },
      reveal: function (path) { return invoke('downloads_reveal', { path: path }); },
    },
    config: {
      get: function () { return invoke('config_get'); },
      set: function (patch) { return invoke('config_set', { patch: patch || {} }); },
    },
    playback: {
      get: function () { return invoke('playback_get'); },
      set: function (state) { return invoke('playback_set', { state: state }); },
      saveNow: function (state) { void invoke('playback_save_now', { state: state }); },
      updateThumbar: function (state) { void invoke('playback_update_thumbar', { state: state }); },
      onThumbarAction: function (cb) { return listen('bitchord-playback:thumbar-action', cb); },
      updateTray: function (state) { void invoke('playback_update_tray', { state: state }); },
      onTrayAction: function (cb) { return listen('bitchord-playback:tray-action', cb); },
      onTrayRpc: function (cb) { return listen('bitchord-playback:tray-rpc', cb); },
      sendTrayRpcResult: function (result) { void invoke('tray_send_rpc_result', { result: result }); },
    },
    connect: {
      snapshot: function () { return invoke('connect_snapshot'); },
      set: function () { return invoke('connect_snapshot'); },
      pair: function () { return Promise.resolve({ ok: false, error: 'Not yet migrated to Rust V1-11-R-SG' }); },
      cancelPairing: function () { return Promise.resolve(); },
      forget: function () { return Promise.resolve(); },
      rescan: function () { return Promise.resolve(); },
      send: function () { return Promise.resolve({ ok: false, error: 'Not yet migrated to Rust V1-11-R-SG' }); },
      onEvent: function (cb) { return listen('bitchord-connect:event', cb); },
    },
    updates: {
      snapshot: function () { return invoke('update_snapshot'); },
      check: function () { return invoke('update_check'); },
      download: function () { return Promise.resolve(); },
      cancel: function () { return Promise.resolve(); },
      install: function () { return Promise.resolve(false); },
      openRelease: function () { return invoke('update_open_release'); },
      onChange: function (cb) { return listen('bitchord-update:event', cb); },
    },
    windowControls: {
      minimize: function () { void invoke('window_minimize'); },
      maximize: function () { void invoke('window_maximize'); },
      close: function () { void invoke('window_close'); },
    },
    window: {
      state: function () { return invoke('window_state'); },
      setFullScreen: function (on) { return invoke('window_set_fullscreen', { on: !!on }); },
      onStateChange: function (cb) { return listen('bitchord-desktop:window-state', cb); },
    },
    openExternal: function (url) { void invoke('open_external', { url: String(url || '') }); },
    exclusiveAudio: {
      supported: function () { return invoke('exclusive_supported'); },
      capabilities: function () { return invoke('exclusive_capabilities'); },
      listDevices: function () { return invoke('exclusive_devices'); },
      state: function () { return invoke('exclusive_state'); },
      start: function () {
        return invoke('exclusive_state').then(function (state) {
          return {
            ok: false,
            error: 'WASAPI Exclusive native module migration pending in V1-11-R-SG',
            fallbackReason: 'pending_rust_migration',
            state: state,
          };
        });
      },
      pause: function () { return Promise.resolve(); },
      resume: function () { return Promise.resolve(); },
      seek: function () { return Promise.resolve(); },
      stop: function () { return Promise.resolve(); },
      onStateChange: function (cb) { return listen('bitchord-exclusive:state', cb); },
    },
  };

  // Relay bridge requests posted by the existing Soul-SG web app to the Rust backend.
  // Matches shared/src/bridge/protocol.ts: protocol=1, channel='bitchord-bridge',
  // direction='to-extension' (request) and direction='to-page' (response).
  var BRIDGE_CHANNEL = 'bitchord-bridge';
  var BRIDGE_PROTOCOL = 1;

  window.addEventListener('message', function (event) {
    if (event.source !== window || event.origin !== location.origin) return;
    var data = event.data;
    if (!data || data.channel !== BRIDGE_CHANNEL || data.direction !== 'to-extension') return;
    if (typeof data.id !== 'string' || typeof data.method !== 'string') return;
    invoke('bridge_call', { request: data })
      .then(function (response) {
        if (response) window.postMessage(response, location.origin);
      })
      .catch(function (err) {
        window.postMessage({
          channel: BRIDGE_CHANNEL,
          protocol: BRIDGE_PROTOCOL,
          direction: 'to-page',
          id: data.id,
          ok: false,
          error: { code: 'internal', message: String(err) },
        }, location.origin);
      });
  });

  // Expose direct lyrics fetch + cancellation helpers for AbortSignal correlation.
  window.bitchordDesktop.lyrics = {
    fetch: function (request, requestId, timeoutMs) {
      return invoke('lyrics_fetch', {
        request: request,
        requestId: requestId ? String(requestId) : null,
        timeoutMs: typeof timeoutMs === 'number' ? timeoutMs : null,
      });
    },
    cancel: function (requestId) { return invoke('lyrics_cancel', { requestId: String(requestId || '') }); },
  };

  // Expose direct restricted YouTube Music proxy helper (anonymous requests only).
  window.bitchordDesktop.yt = {
    fetch: function (request, requestId) {
      return invoke('yt_fetch', {
        request: request,
        requestId: requestId ? String(requestId) : null,
      });
    },
    cancel: function (requestId) { return invoke('lyrics_cancel', { requestId: String(requestId || '') }); },
  };

  // Route ONLY exact allow-listed YouTube Music URLs (matching extension/lib/rules.ts)
  // through Rust yt_fetch so WebView2 never hits missing-CORS "Failed to fetch" errors.
  // All other origins/requests pass directly to native window.fetch unchanged.
  if (typeof window.fetch === 'function') {
    var nativeFetch = window.fetch.bind(window);
    var ytReqSeq = 0;

    function shouldProxyToRustYt(rawUrl, method) {
      var u;
      try { u = new URL(rawUrl, location.href); } catch (_) { return false; }
      if (u.protocol !== 'https:' || u.username || u.password) return false;
      var h = u.hostname;
      var p = u.pathname;
      var m = (method || 'GET').toUpperCase();
      if ((h === 'music.youtube.com' || h === 'www.youtube.com') && p.indexOf('/youtubei/') === 0) return true;
      if (h === 'www.youtube.com' && p.indexOf('/api/jnn/') === 0) return true;
      if ((m === 'GET' || m === 'HEAD') && h === 'www.youtube.com' && (p === '/sw.js_data' || p === '/iframe_api' || p.indexOf('/s/player/') === 0)) return true;
      // GoogleVideo audio/video delivery (matching extension/lib/rules.ts rules 6 & 7).
      if ((h === 'googlevideo.com' || h.endsWith('.googlevideo.com')) && (p === '/videoplayback' || p === '/initplayback') && (m === 'GET' || m === 'HEAD' || m === 'POST')) return true;
      return false;
    }

    function base64ToBytes(b64) {
      var bin = atob(b64);
      var out = new Uint8Array(bin.length);
      for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
      return out;
    }

    function bytesToBase64(bytes) {
      var bin = '';
      for (var i = 0; i < bytes.length; i += 0x8000) {
        bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
      }
      return btoa(bin);
    }

    window.fetch = async function (input, init) {
      var reqObj = (typeof Request !== 'undefined' && input instanceof Request) ? input : null;
      var rawUrl = reqObj ? reqObj.url : String(input);
      var method = ((init && init.method) || (reqObj && reqObj.method) || 'GET').toUpperCase();
      if (!shouldProxyToRustYt(rawUrl, method)) {
        return nativeFetch(input, init);
      }

      var signal = (init && init.signal) || (reqObj && reqObj.signal) || null;
      if (signal && signal.aborted) {
        throw signal.reason || new DOMException('Aborted', 'AbortError');
      }

      var headers = {};
      try {
        var hdrs = new Headers((init && init.headers) || (reqObj && reqObj.headers) || undefined);
        hdrs.forEach(function (val, key) { headers[key] = val; });
      } catch (_) {}

      var body = undefined;
      var bodyEncoding = undefined;
      if (method !== 'GET' && method !== 'HEAD') {
        var rawBody = (init && init.body !== undefined) ? init.body : undefined;
        if (rawBody === undefined && reqObj) {
          var cloned = reqObj.clone();
          var buf = new Uint8Array(await cloned.arrayBuffer());
          if (buf.length > 0) {
            body = new TextDecoder().decode(buf);
            bodyEncoding = 'text';
          }
        } else if (typeof rawBody === 'string') {
          body = rawBody;
          bodyEncoding = 'text';
        } else if (rawBody instanceof ArrayBuffer) {
          body = bytesToBase64(new Uint8Array(rawBody));
          bodyEncoding = 'base64';
        } else if (ArrayBuffer.isView(rawBody)) {
          body = bytesToBase64(new Uint8Array(rawBody.buffer, rawBody.byteOffset, rawBody.byteLength));
          bodyEncoding = 'base64';
        } else if (rawBody != null) {
          body = await new Response(rawBody).text();
          bodyEncoding = 'text';
        }
      }

      var reqId = 'yt-' + Date.now().toString(36) + '-' + (++ytReqSeq).toString(36);
      var onAbort = function () { void invoke('lyrics_cancel', { requestId: reqId }).catch(function () {}); };
      if (signal) signal.addEventListener('abort', onAbort, { once: true });

      try {
        var resp = await invoke('yt_fetch', {
          request: {
            url: rawUrl,
            method: method,
            headers: headers,
            body: body,
            bodyEncoding: bodyEncoding,
          },
          requestId: reqId,
        });
        if (signal && signal.aborted) {
          throw signal.reason || new DOMException('Aborted', 'AbortError');
        }
        var cleanHeaders = new Headers();
        if (resp.headers && typeof resp.headers === 'object') {
          Object.keys(resp.headers).forEach(function (k) {
            var lk = k.toLowerCase();
            if (lk === 'content-encoding' || lk === 'content-length' || lk === 'transfer-encoding' || lk === 'set-cookie') return;
            try { cleanHeaders.set(k, resp.headers[k]); } catch (_) {}
          });
        }
        var nullBody = resp.status === 204 || resp.status === 205 || resp.status === 304 || method === 'HEAD';
        var payload = nullBody
          ? null
          : (resp.bodyEncoding === 'base64' ? base64ToBytes(resp.body) : resp.body);
        return new Response(payload, { status: resp.status, headers: cleanHeaders });
      } catch (err) {
        if (signal && signal.aborted) {
          throw signal.reason || new DOMException('Aborted', 'AbortError');
        }
        var msg = (err && err.message) ? err.message : String(err);
        throw new TypeError('YouTube request failed: ' + msg);
      } finally {
        if (signal) signal.removeEventListener('abort', onAbort);
      }
    };
  }

  // Expose anonymous YouTube Music playlist importer (local snapshots, no Google sign-in required).
  window.bitchordDesktop.playlistImport = {
    preview: function (url, requestId) {
      return invoke('playlist_import_preview', {
        url: String(url || ''),
        requestId: requestId ? String(requestId) : null,
      });
    },
    cancel: function (requestId) {
      return invoke('lyrics_cancel', { requestId: String(requestId || '') });
    },
    save: function (playlist) {
      return invoke('playlist_import_save', { playlist: playlist });
    },
    list: function () { return invoke('imported_playlists_list'); },
    get: function (id) { return invoke('imported_playlists_get', { id: String(id || '') }); },
    remove: function (id) { return invoke('imported_playlists_remove', { id: String(id || '') }); },
  };

  window.bitchordDesktop.downloads.stats = function () {
    return invoke('downloads_stats');
  };
  window.bitchordDesktop.downloads.locationStatus = function () {
    return invoke('downloads_location_status');
  };
  window.bitchordDesktop.downloads.pickFolder = function (initialDir) {
    return invoke('downloads_pick_folder', { initialDir: initialDir ? String(initialDir) : null });
  };
  window.bitchordDesktop.downloads.checkSpace = function (requiredBytes) {
    return invoke('downloads_check_space', { requiredBytes: Math.max(0, Number(requiredBytes) || 0) });
  };
  window.bitchordDesktop.downloads.setLocation = function (dir, migrateExisting) {
    return invoke('downloads_set_location', { dir: String(dir || ''), migrateExisting: !!migrateExisting });
  };
  window.bitchordDesktop.downloads.onLocationUpdated = function (cb) {
    return listen('soulsg-downloads:location-updated', cb);
  };
  window.bitchordDesktop.downloads.onMigrationProgress = function (cb) {
    return listen('soulsg-downloads:migration-progress', cb);
  };
  window.bitchordDesktop.downloads.saveThumbnail = function (name, extension, bytes) {
    var view;
    if (bytes instanceof Uint8Array) view = bytes;
    else if (bytes instanceof ArrayBuffer) view = new Uint8Array(bytes);
    else if (ArrayBuffer.isView(bytes)) view = new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    else view = new Uint8Array(bytes || []);
    if (!view || view.byteLength === 0) return Promise.resolve(null);
    var bin = '';
    for (var i = 0; i < view.length; i += 0x8000) {
      bin += String.fromCharCode.apply(null, view.subarray(i, i + 0x8000));
    }
    return invoke('downloads_save_thumbnail', {
      name: String(name || 'Track'),
      extension: String(extension || 'jpg'),
      bytesBase64: btoa(bin),
    });
  };
  window.bitchordDesktop.downloads.fetchCover = async function (url) {
    var res = await invoke('downloads_fetch_cover', { url: String(url || '') });
    if (!res || !res.bytesBase64) return null;
    var bin = atob(res.bytesBase64);
    var out = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return { mime: res.mime || 'image/jpeg', bytes: out };
  };

  // Expose persistent Rust-managed playback cache (completely separate from Downloads).
  window.bitchordDesktop.playbackCache = {
    status: function () { return invoke('cache_status'); },
    listDrives: function () { return invoke('cache_list_drives'); },
    pickFolder: function (initialDir) {
      return invoke('cache_pick_folder', { initialDir: initialDir ? String(initialDir) : null });
    },
    dismissSetup: function () { return invoke('cache_dismiss_setup'); },
    setDir: function (dir) { return invoke('cache_set_dir', { dir: String(dir || '') }); },
    setLimitMb: function (limitMb) { return invoke('cache_set_limit_mb', { limitMb: Number(limitMb) }); },
    lookup: function (trackId) { return invoke('cache_lookup', { trackId: String(trackId || '') }); },
    markActive: function (trackId, active) {
      void invoke('cache_mark_active', { trackId: String(trackId || ''), active: !!active });
    },
    save: async function (trackId, ext, title, artist, bytes) {
      var view;
      if (bytes instanceof Uint8Array) view = bytes;
      else if (bytes instanceof ArrayBuffer) view = new Uint8Array(bytes);
      else if (ArrayBuffer.isView(bytes)) view = new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      else view = new Uint8Array(bytes || []);
      if (!view || view.byteLength === 0) return null;

      var sid = await invoke('cache_begin', {
        trackId: String(trackId || ''),
        ext: String(ext || 'm4a'),
        title: String(title || ''),
        artist: String(artist || ''),
        expectedBytes: view.byteLength,
      });
      if (!sid) return null;
      var CHUNK_SIZE = 256 * 1024;
      try {
        for (var offset = 0; offset < view.byteLength; offset += CHUNK_SIZE) {
          var slice = view.subarray(offset, Math.min(offset + CHUNK_SIZE, view.byteLength));
          var bin = '';
          for (var i = 0; i < slice.length; i += 0x8000) {
            bin += String.fromCharCode.apply(null, slice.subarray(i, i + 0x8000));
          }
          await invoke('cache_append_chunk', { sessionId: sid, chunkBase64: btoa(bin) });
        }
        return await invoke('cache_commit', { sessionId: sid, expectedBytes: view.byteLength });
      } catch (err) {
        void invoke('cache_abort', { sessionId: sid }).catch(function () {});
        throw err;
      }
    },
    clear: function () { return invoke('cache_clear'); },
    downloadFromUrl: function (trackId, url, ext, title, artist, expectedBytes) {
      return invoke('cache_download_url', {
        trackId: String(trackId || ''),
        url: String(url || ''),
        ext: String(ext || 'm4a'),
        title: String(title || ''),
        artist: String(artist || ''),
        expectedBytes: typeof expectedBytes === 'number' && expectedBytes > 0 ? Math.floor(expectedBytes) : null,
      });
    },
    diag: function (event, trackId, detail) {
      void invoke('playback_diag', {
        event: String(event || ''),
        trackId: String(trackId || ''),
        detail: detail ? String(detail) : null,
      }).catch(function () {});
    },
    onUpdated: function (cb) { return listen('soulsg-cache:updated', cb); },
    onMigrationProgress: function (cb) { return listen('soulsg-cache:migration-progress', cb); },
  };

  // Expose native local user-created playlists (login-free, separate from imported playlists).
  window.bitchordDesktop.localPlaylists = {
    list: function () { return invoke('local_playlists_list'); },
    get: function (id) { return invoke('local_playlists_get', { id: String(id || '') }); },
    create: function (name) { return invoke('local_playlists_create', { name: String(name || '') }); },
    addTrack: function (playlistId, track) {
      return invoke('local_playlists_add_track', {
        playlistId: String(playlistId || ''),
        track: track,
      });
    },
    removeTrack: function (playlistId, trackKey) {
      return invoke('local_playlists_remove_track', {
        playlistId: String(playlistId || ''),
        trackKey: String(trackKey || ''),
      });
    },
    delete: function (playlistId) {
      return invoke('local_playlists_delete', { playlistId: String(playlistId || '') });
    },
    onUpdated: function (cb) { return listen('soulsg-local-playlists:updated', cb); },
  };

  // Expose persistent SQLite local listening History (login-free).
  window.bitchordDesktop.history = {
    recordPlay: function (payload) { return invoke('history_record_play', { payload: payload }); },
    savePosition: function (trackId, positionMs, durationMs, completed, listenedDeltaMs) {
      return invoke('history_save_position', {
        trackId: String(trackId || ''),
        positionMs: Math.max(0, Math.floor(Number(positionMs) || 0)),
        durationMs: Math.max(0, Math.floor(Number(durationMs) || 0)),
        completed: !!completed,
        listenedDeltaMs: Math.max(0, Math.floor(Number(listenedDeltaMs) || 0)),
      });
    },
    flush: function () { return invoke('history_flush'); },
    list: function (cursor, limit, filter, searchQuery) {
      return invoke('history_list', {
        cursor: cursor || null,
        limit: typeof limit === 'number' ? Math.floor(limit) : null,
        filter: filter ? String(filter) : null,
        searchQuery: searchQuery ? String(searchQuery) : null,
      });
    },
    remove: function (ids) { return invoke('history_remove', { ids: Array.isArray(ids) ? ids : [] }); },
    undoRemove: function (ids) { return invoke('history_undo_remove', { ids: Array.isArray(ids) ? ids : [] }); },
    clear: function (resetLifetime) {
      return invoke('history_clear', { resetLifetime: !!resetLifetime });
    },
    getResumePoint: function (trackId) { return invoke('history_get_resume_point', { trackId: String(trackId || '') }); },
    getContinueListening: function () { return invoke('history_get_continue_listening'); },
    getFilterCounts: function (searchQuery) {
      return invoke('history_get_filter_counts', {
        searchQuery: searchQuery ? String(searchQuery) : null,
      });
    },
    getSettings: function () { return invoke('history_get_settings'); },
    setPrivateMode: function (enabled) { return invoke('history_set_private_mode', { enabled: !!enabled }); },
    setAutoCleanup: function (days) { return invoke('history_set_autocleanup', { days: Math.floor(Number(days) || 0) }); },
    setReduceAnimations: function (enabled) { return invoke('history_set_reduce_animations', { enabled: !!enabled }); },
    getLifetimeTotal: function () { return invoke('history_get_lifetime_total'); },
    updateListeningSession: function (sessionId, trackId, dayKey, cumulativeMs, ended) {
      return invoke('history_update_listening_session', {
        sessionId: String(sessionId || ''),
        trackId: String(trackId || ''),
        dayKey: String(dayKey || ''),
        cumulativeMs: Math.max(0, Math.floor(Number(cumulativeMs) || 0)),
        ended: !!ended,
      });
    },
    stats: function (range, todayDayKey) {
      return invoke('history_stats', {
        range: String(range || 'all'),
        todayDayKey: String(todayDayKey || ''),
      });
    },
    exportFile: function (format) { return invoke('history_export', { format: String(format || 'json') }); },
    importPickAndPreview: function () { return invoke('history_import_pick_and_preview'); },
    importCommit: function (path, replace) {
      return invoke('history_import_commit', { path: String(path || ''), replace: !!replace });
    },
    onUpdated: function (cb) { return listen('history://updated', cb); },
  };

  // Forward backend bridge events back into window messages.
  listen('bitchord-bridge:event', function (payload) {
    window.postMessage({ channel: 'bitchord-bridge', direction: 'event', payload: payload }, location.origin);
  });
})();
