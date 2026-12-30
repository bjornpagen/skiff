// In-app WKWebView surface for local HTML briefings & artifacts alongside the desktop.
//
// Keeps a small bounded history (up to 8 deduplicated URLs) and an LRU cache of up to 4 live
// WKWebView instances so collapsing to the floating Liquid-Glass pill or switching between
// recent briefs preserves scroll offset, DOM state, and unsent <textarea> notes without
// reloading. Injects a clean WKUserScript bridge exposing `window.skiffSurface.commit(...)`
// on loopback origins, an Apple Pencil scroll-guard preventing accidental Scribble ink while
// scrolling, a Pencil highlight-to-Quote/Cut pill, and native PencilKit Red-Pen markup.
import SkiffView
import SkiffWire
import SwiftUI
import UIKit
import WebKit

/// How the in-app web surface is presented alongside the single-lifetime `SkiffScreen`.
enum SurfacePresentation: Equatable, Sendable {
    /// Completely hidden; desktop stays full-screen.
    case hidden
    /// Unobtrusive floating Liquid-Glass pill at top-trailing edge; desktop stays full-screen
    /// while cached `WKWebView` instances stay warm in memory.
    case collapsed
    /// Side-by-side split pane (landscape / wide container): desktop on the left, web surface
    /// on the right occupying `fraction` of the container width (`0.32...0.68`).
    case split(fraction: CGFloat)
    /// Floating overlay drawer (~88% of bounds); desktop stays full-screen underneath with
    /// zero RandR resize.
    case sheet
}

/// Preferred open presentation remembered across collapse/restore cycles.
enum SurfaceExpandedStyle: Equatable, Sendable {
    case split(fraction: CGFloat)
    case sheet
}

/// Effective presentation resolved for a concrete container geometry.
enum SurfaceEffectiveMode: Equatable, Sendable {
    case hidden
    case collapsed
    case split(committed: CGFloat, visual: CGFloat)
    case sheet
}

/// Pure geometry calculations for placing the desktop and web surface.
struct SurfaceLayout: Equatable, Sendable {
    static let coordinateSpaceName = "skiff.desk.root"
    static let minSplitFraction: CGFloat = 0.32
    static let maxSplitFraction: CGFloat = 0.68
    static let defaultSplitFraction: CGFloat = 0.48
    static let minWidthForSplit: CGFloat = 680
    static let splitDividerHitWidth: CGFloat = 20
    static let sheetWidthFraction: CGFloat = 0.88
    static let sheetHeightFraction: CGFloat = 0.88

    let containerSize: CGSize
    let mode: SurfaceEffectiveMode

    static func canSplit(in size: CGSize) -> Bool {
        size.width > size.height && size.width >= minWidthForSplit
    }

    static func clampSplitFraction(_ fraction: CGFloat) -> CGFloat {
        guard fraction.isFinite else { return defaultSplitFraction }
        return min(maxSplitFraction, max(minSplitFraction, fraction))
    }

    init(
        presentation: SurfacePresentation,
        containerSize: CGSize,
        activeDragFraction: CGFloat? = nil
    ) {
        self.containerSize = containerSize
        switch presentation {
        case .hidden:
            self.mode = .hidden
        case .collapsed:
            self.mode = .collapsed
        case .sheet:
            self.mode = .sheet
        case .split(let rawFraction):
            if Self.canSplit(in: containerSize) {
                let committed = Self.clampSplitFraction(rawFraction)
                let visual = activeDragFraction.map(Self.clampSplitFraction) ?? committed
                self.mode = .split(committed: committed, visual: visual)
            } else {
                // Portrait or narrow multitasking window: degrade gracefully to overlay sheet
                // without clobbering the user's split preference for landscape.
                self.mode = .sheet
            }
        }
    }

    var canToggleSplit: Bool {
        Self.canSplit(in: containerSize)
    }

    /// Committed desktop width passed to `SkiffScreen`.
    ///
    /// Uses the committed split fraction (not the live drag fraction) so dragging the divider
    /// tracks at 120 Hz without spamming intermediate RandR `DisplayWish` resizes, and stays
    /// full-screen in `.hidden`, `.collapsed`, and `.sheet`.
    var desktopWidth: CGFloat {
        guard containerSize.width > 0 else { return 0 }
        switch mode {
        case .hidden, .collapsed, .sheet:
            return containerSize.width
        case .split(let committed, _):
            let drawer = round(containerSize.width * committed)
            return max(1, containerSize.width - drawer)
        }
    }

    /// Visual width of the split drawer pane (tracks finger live during divider drags).
    var splitDrawerWidth: CGFloat {
        guard containerSize.width > 0 else { return 0 }
        switch mode {
        case .split(_, let visual):
            return max(240, min(containerSize.width - 160, round(containerSize.width * visual)))
        case .hidden, .collapsed, .sheet:
            return 0
        }
    }
}

/// Navigation routing policy separating local loopback surfaces from external Safari links.
enum SurfaceURLPolicy {
    /// Returns `true` for loopback / `.localhost` hosts meant to stay inside the in-app surface.
    static func isLocalSurfaceHost(_ host: String?) -> Bool {
        guard let raw = host?.lowercased(), !raw.isEmpty else { return false }
        if raw == "localhost" || raw == "127.0.0.1" || raw == "::1" || raw == "[::1]" {
            return true
        }
        return raw.hasSuffix(".localhost")
    }

    /// Returns `true` when a `skiffCommit` message comes from a local loopback main frame.
    ///
    /// Pages served with `Content-Security-Policy: sandbox` (without `allow-same-origin`) have an
    /// opaque security origin (`securityOriginHost == ""`), so we fall back to the main frame's
    /// request URL host or the web view's current URL host.
    static func isLocalCommitOrigin(
        isMainFrame: Bool,
        securityOriginHost: String,
        requestURL: URL?,
        webViewURL: URL?
    ) -> Bool {
        guard isMainFrame else { return false }
        let commitHost: String?
        if !securityOriginHost.isEmpty {
            commitHost = securityOriginHost
        } else if let requestHost = requestURL?.host(), !requestHost.isEmpty {
            commitHost = requestHost
        } else {
            commitHost = webViewURL?.host()
        }
        return isLocalSurfaceHost(commitHost)
    }

    /// Returns `true` when an activated link or popup should hand off to Safari / iOS.
    static func shouldOpenExternally(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased() else { return false }
        if scheme == "about" || scheme == "blob" || scheme == "data" {
            return false
        }
        if scheme == "http" || scheme == "https" {
            return !isLocalSurfaceHost(url.host())
        }
        return true
    }
}

/// Unix-generic surface bridge injected at `.atDocumentStart` into every `SurfaceWebSlot`.
///
/// 1. Exposes `window.skiffSurface.commit(...)` ONLY on local loopback / `*.localhost` origins,
///    forwarding directly to Swift via `WKScriptMessageHandlerWithReply` (`skiffCommit`).
/// 2. Guards unfocused editable `<textarea>` / text `<input>` elements with `readOnly = true`
///    so iPadOS `UIIndirectScribbleInteraction` never hijacks Apple Pencil scroll drags into
///    accidental handwriting ink; unlocks on deliberate tap (`click`) or hardware `Tab` and
///    re-locks on `blur` / `focusout`.
/// 3. Presents a closed Shadow DOM floating `Quote` | `Cut` pill when non-editable page text
///    (2..2000 chars) is highlighted on pages that contain an enabled `textarea[data-note]`,
///    appending formatted markdown straight into the nearest note without popping the keyboard.
enum SurfaceBridge {
    static let commitHandlerName = "skiffCommit"
    static let toastHandlerName = "skiffToast"

    static let userScriptSource: String = #"""
    (() => {
      if (window.__skiffSurfaceBridgeInstalled) return;
      window.__skiffSurfaceBridgeInstalled = true;

      function isLocalSurfaceHost(hostname) {
        const host = String(hostname || "").toLowerCase();
        if (!host) return false;
        if (
          host === "localhost" ||
          host === "127.0.0.1" ||
          host === "::1" ||
          host === "[::1]"
        ) {
          return true;
        }
        return host.endsWith(".localhost");
      }

      if (isLocalSurfaceHost(window.location && window.location.hostname)) {
        try {
          const surfaceAPI = Object.freeze({
            commit(opts) {
              const payload =
                typeof opts === "string"
                  ? { text: opts, submit: true }
                  : {
                      text: opts && typeof opts.text === "string" ? opts.text : "",
                      submit: opts && typeof opts.submit === "boolean" ? opts.submit : true
                    };
              const handler =
                window.webkit &&
                window.webkit.messageHandlers &&
                window.webkit.messageHandlers.skiffCommit;
              if (!handler || typeof handler.postMessage !== "function") {
                return Promise.resolve({ ok: false, reason: "unavailable" });
              }
              return handler.postMessage(payload);
            }
          });
          Object.defineProperty(window, "skiffSurface", {
            value: surfaceAPI,
            configurable: false,
            enumerable: true,
            writable: false
          });
        } catch (_) {}
      }

      function postToast(text) {
        if (typeof text !== "string" || text.length === 0) return;
        try {
          const handler =
            window.webkit &&
            window.webkit.messageHandlers &&
            window.webkit.messageHandlers.skiffToast;
          if (handler) handler.postMessage({ kind: "toast", text });
        } catch (_) {}
      }

      function asElement(node) {
        if (!node) return null;
        return node.nodeType === 1 ? node : node.parentElement || null;
      }

      // MARK: iPadOS Apple Pencil Scroll-Guard (UIIndirectScribbleInteraction)

      const GUARDED_INPUT_TYPES = new Set([
        "",
        "text",
        "search",
        "url",
        "email",
        "tel",
        "number"
      ]);

      let scrollGuardObserver = null;
      let unlockingField = null;
      let lastTabKeydownAt = 0;

      function isGuardableField(el) {
        if (!el || el.nodeType !== 1) return false;
        const tag = el.tagName ? String(el.tagName).toUpperCase() : "";
        if (tag !== "TEXTAREA") {
          if (tag !== "INPUT") return false;
          const rawType = typeof el.getAttribute === "function" ? el.getAttribute("type") : "";
          const normalized = String(rawType || "").trim().toLowerCase();
          if (!GUARDED_INPUT_TYPES.has(normalized)) return false;
        }
        if (el.disabled) return false;
        if (el.dataset && el.dataset.skiffScrollGuard === "1") return true;
        if (el.readOnly || (typeof el.hasAttribute === "function" && el.hasAttribute("readonly"))) {
          return false;
        }
        return true;
      }

      function guardField(el) {
        if (!isGuardableField(el)) return;
        try {
          el.dataset.skiffScrollGuard = "1";
          if (document.activeElement !== el) {
            el.readOnly = true;
          }
        } catch (_) {}
      }

      function guardSubtree(root) {
        if (!root) return;
        if (root.nodeType === 1 && isGuardableField(root)) {
          guardField(root);
        }
        if (typeof root.querySelectorAll === "function") {
          const fields = root.querySelectorAll("textarea, input");
          for (let i = 0; i < fields.length; i++) {
            guardField(fields[i]);
          }
        }
      }

      function unlockField(el) {
        if (!el || !el.dataset || el.dataset.skiffScrollGuard !== "1") return false;
        const wasReadOnly = !!el.readOnly;
        try {
          el.readOnly = false;
        } catch (_) {}
        return wasReadOnly;
      }

      function unlockAndFocusField(el) {
        if (!el || !el.dataset || el.dataset.skiffScrollGuard !== "1") return;
        const wasReadOnly = unlockField(el);
        if (!wasReadOnly) return;
        unlockingField = el;
        try {
          if (document.activeElement === el && typeof el.blur === "function") {
            el.blur();
          }
          if (typeof el.focus === "function") {
            el.focus();
          }
        } catch (_) {
        } finally {
          unlockingField = null;
        }
      }

      function relockField(el) {
        if (!el || el === unlockingField) return;
        if (el.dataset && el.dataset.skiffScrollGuard === "1" && document.activeElement !== el) {
          try {
            el.readOnly = true;
          } catch (_) {}
        }
      }

      function findLabelTarget(label) {
        if (!label) return null;
        if (label.control) return label.control;
        const htmlFor = typeof label.getAttribute === "function" ? label.getAttribute("for") : "";
        if (htmlFor) {
          return document.getElementById(htmlFor);
        }
        if (typeof label.querySelector === "function") {
          return label.querySelector("textarea, input");
        }
        return null;
      }

      function startScrollGuard() {
        guardSubtree(document);
        if (scrollGuardObserver) return;
        const root = document.documentElement || document;
        if (!root || typeof MutationObserver !== "function") return;
        scrollGuardObserver = new MutationObserver((mutations) => {
          for (let i = 0; i < mutations.length; i++) {
            const added = mutations[i].addedNodes;
            for (let j = 0; j < added.length; j++) {
              const node = added[j];
              if (node && node.nodeType === 1) {
                guardSubtree(node);
              }
            }
          }
        });
        scrollGuardObserver.observe(root, { childList: true, subtree: true });
      }

      if (document.readyState !== "loading") {
        startScrollGuard();
      } else {
        document.addEventListener("DOMContentLoaded", startScrollGuard, { once: true });
      }

      document.addEventListener(
        "click",
        (e) => {
          const target = asElement(e && e.target);
          if (!target) return;

          if (target.dataset && target.dataset.skiffScrollGuard === "1") {
            unlockAndFocusField(target);
            return;
          }

          const label = typeof target.closest === "function" ? target.closest("label") : null;
          if (label) {
            const control = findLabelTarget(label);
            if (control && control.dataset && control.dataset.skiffScrollGuard === "1") {
              unlockAndFocusField(control);
              return;
            }
          }

          const paraToggle =
            typeof target.closest === "function" ? target.closest("[data-para-toggle]") : null;
          if (paraToggle) {
            const para =
              typeof paraToggle.closest === "function" ? paraToggle.closest(".draft-para") : null;
            if (para && typeof para.querySelector === "function") {
              const pad = para.querySelector(".dp-pad");
              const ta = para.querySelector("textarea");
              if (ta && (!pad || pad.hidden)) {
                unlockField(ta);
              }
            }
          }
        },
        true
      );

      document.addEventListener(
        "keydown",
        (e) => {
          if (e && e.key === "Tab") {
            lastTabKeydownAt = Date.now();
          }
        },
        true
      );

      document.addEventListener(
        "focusin",
        (e) => {
          const el = asElement(e && e.target);
          if (!el || !el.dataset || el.dataset.skiffScrollGuard !== "1") return;
          if (Date.now() - lastTabKeydownAt < 150) {
            unlockField(el);
          }
        },
        true
      );

      function handleFieldBlur(e) {
        const el = asElement(e && e.target);
        if (!el || el === unlockingField) return;
        if (!el.dataset || el.dataset.skiffScrollGuard !== "1") return;
        relockField(el);
        queueMicrotask(() => relockField(el));
      }

      document.addEventListener("blur", handleFieldBlur, true);
      document.addEventListener("focusout", handleFieldBlur, true);

      // MARK: Pencil Highlight-to-Quote & Cut Floating Pill (Closed Shadow DOM)

      const MIN_QUOTE_LEN = 2;
      const MAX_QUOTE_LEN = 2000;
      const DEBOUNCE_MS = 140;
      const NOTE_SELECTOR = "textarea[data-note]";
      const SCOPE_SELECTORS = [
        ".draft-para",
        ".dec",
        ".draft-card",
        ".vc-block",
        "li.adopted",
        "figure",
        "section",
        "[data-collect]"
      ];

      let pillHost = null;
      let pillEl = null;
      let selectionTimer = null;
      let interactingResetTimer = null;
      let pillInteracting = false;
      let activeSelection = null;

      function hasEnabledNoteTextarea() {
        if (!document || typeof document.querySelectorAll !== "function") return false;
        const all = document.querySelectorAll(NOTE_SELECTOR);
        for (let i = 0; i < all.length; i++) {
          if (all[i] && !all[i].disabled) return true;
        }
        return false;
      }

      function isEditableNode(node) {
        let el = asElement(node);
        while (el) {
          const tag = el.tagName ? String(el.tagName).toUpperCase() : "";
          if (tag === "INPUT" || tag === "TEXTAREA") return true;
          if (el.isContentEditable) return true;
          if (typeof el.getAttribute === "function") {
            const ce = el.getAttribute("contenteditable");
            if (ce === "" || ce === "true" || ce === "plaintext-only") return true;
          }
          el = el.parentElement || null;
        }
        return false;
      }

      function isInsidePill(node) {
        if (!pillHost || !node) return false;
        if (node === pillHost) return true;
        return typeof pillHost.contains === "function" && pillHost.contains(node);
      }

      function formatQuoteBlock(text, isCut) {
        const quoted = "> " + text.replace(/\n+/g, "\n> ") + "\n";
        return isCut ? quoted + "Cut / drop this.\n" : quoted;
      }

      function findNearestNoteTextarea(anchorNode, selectionRect) {
        const startEl = asElement(anchorNode);
        if (startEl && typeof startEl.closest === "function") {
          for (let i = 0; i < SCOPE_SELECTORS.length; i++) {
            const scope = startEl.closest(SCOPE_SELECTORS[i]);
            if (scope && typeof scope.querySelector === "function") {
              const candidate = scope.querySelector(NOTE_SELECTOR);
              if (candidate && !candidate.disabled) return candidate;
            }
          }
        }

        const all =
          document && typeof document.querySelectorAll === "function"
            ? document.querySelectorAll(NOTE_SELECTOR)
            : [];
        if (!all || all.length === 0) return null;

        let best = null;
        let bestDist = Infinity;
        for (let i = 0; i < all.length; i++) {
          const ta = all[i];
          if (!ta || ta.disabled) continue;
          if (!best) best = ta;
          if (selectionRect && typeof ta.getBoundingClientRect === "function") {
            const r = ta.getBoundingClientRect();
            if (r && (r.width > 0 || r.height > 0)) {
              const dist = Math.abs(r.top - selectionRect.bottom);
              if (dist < bestDist) {
                bestDist = dist;
                best = ta;
              }
            }
          }
        }
        return best;
      }

      function revealNoteContainer(el) {
        let cur = el ? el.parentElement : null;
        while (cur) {
          if (cur.tagName && String(cur.tagName).toUpperCase() === "DETAILS" && !cur.open) {
            cur.open = true;
          }
          if (cur.classList && cur.classList.contains("dp-pad") && cur.hidden) {
            cur.hidden = false;
            const para = typeof cur.closest === "function" ? cur.closest(".draft-para") : null;
            const toggle =
              para && typeof para.querySelector === "function"
                ? para.querySelector("[data-para-toggle]")
                : null;
            if (toggle) toggle.setAttribute("aria-expanded", "true");
          }
          cur = cur.parentElement;
        }
      }

      function hidePill() {
        if (selectionTimer !== null) {
          clearTimeout(selectionTimer);
          selectionTimer = null;
        }
        if (interactingResetTimer !== null) {
          clearTimeout(interactingResetTimer);
          interactingResetTimer = null;
        }
        pillInteracting = false;
        activeSelection = null;
        if (pillEl) {
          pillEl.style.display = "none";
          pillEl.style.visibility = "hidden";
        }
      }

      function applyQuoteAction(isCut) {
        const snapshot = activeSelection;
        hidePill();
        if (!snapshot || !snapshot.text) return;

        const block = formatQuoteBlock(snapshot.text, isCut);
        try {
          const sel = window.getSelection();
          if (sel && typeof sel.removeAllRanges === "function") {
            sel.removeAllRanges();
          }
        } catch (_) {}

        const ta = findNearestNoteTextarea(snapshot.anchorNode, snapshot.rect);
        if (!ta) return;

        revealNoteContainer(ta);
        const existing = typeof ta.value === "string" ? ta.value : "";
        if (existing.trim().length === 0) {
          ta.value = block;
        } else {
          ta.value = existing.replace(/\s+$/, "") + "\n\n" + block;
        }

        try {
          ta.dispatchEvent(new Event("input", { bubbles: true }));
        } catch (_) {}

        postToast(isCut ? "Marked cut in notes" : "Quoted into note");
      }

      function ensurePill() {
        if (pillEl && pillHost && pillHost.isConnected) return pillEl;
        const mount = document.body || document.documentElement;
        if (!mount || typeof document.createElement !== "function") return null;

        if (!pillHost) {
          pillHost = document.createElement("div");
          pillHost.setAttribute("data-skiff-quote-pill", "");
          pillHost.style.position = "fixed";
          pillHost.style.left = "0";
          pillHost.style.top = "0";
          pillHost.style.width = "0";
          pillHost.style.height = "0";
          pillHost.style.overflow = "visible";
          pillHost.style.zIndex = "2147483647";
          pillHost.style.pointerEvents = "none";
          pillHost.style.margin = "0";
          pillHost.style.padding = "0";
          pillHost.style.border = "0";
          pillHost.style.background = "transparent";

          const shadow = pillHost.attachShadow({ mode: "closed" });
          const style = document.createElement("style");
          style.textContent =
            ":host { all: initial; }" +
            ".pill {" +
            "  position: fixed;" +
            "  left: 0; top: 0;" +
            "  display: none;" +
            "  align-items: center;" +
            "  gap: 2px;" +
            "  padding: 3px;" +
            "  border-radius: 999px;" +
            "  background: rgba(24, 24, 28, 0.92);" +
            "  -webkit-backdrop-filter: blur(18px);" +
            "  backdrop-filter: blur(18px);" +
            "  border: 0.5px solid rgba(255, 255, 255, 0.22);" +
            "  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.42);" +
            "  pointer-events: auto;" +
            "  user-select: none;" +
            "  -webkit-user-select: none;" +
            "  -webkit-touch-callout: none;" +
            "  touch-action: manipulation;" +
            "  font-family: -apple-system, BlinkMacSystemFont, system-ui, sans-serif;" +
            "}" +
            ".chip {" +
            "  appearance: none;" +
            "  border: 0;" +
            "  margin: 0;" +
            "  background: transparent;" +
            "  color: #f5f5f7;" +
            "  font: 600 13px/1 -apple-system, BlinkMacSystemFont, system-ui, sans-serif;" +
            "  letter-spacing: -0.01em;" +
            "  padding: 8px 13px;" +
            "  min-height: 32px;" +
            "  border-radius: 999px;" +
            "  cursor: pointer;" +
            "  white-space: nowrap;" +
            "  -webkit-tap-highlight-color: transparent;" +
            "}" +
            ".chip:active { background: rgba(255, 255, 255, 0.16); }" +
            ".chip-cut { color: #ff6961; }" +
            ".sep {" +
            "  width: 0.5px;" +
            "  height: 16px;" +
            "  background: rgba(255, 255, 255, 0.18);" +
            "  flex: 0 0 auto;" +
            "}";

          pillEl = document.createElement("div");
          pillEl.className = "pill";

          const markInteracting = (e) => {
            pillInteracting = true;
            if (e && typeof e.stopPropagation === "function") e.stopPropagation();
            if (interactingResetTimer !== null) clearTimeout(interactingResetTimer);
            interactingResetTimer = setTimeout(() => {
              pillInteracting = false;
              interactingResetTimer = null;
            }, 400);
          };

          const preventMouseFocusLoss = (e) => {
            if (e && typeof e.preventDefault === "function") e.preventDefault();
            markInteracting(e);
          };

          pillEl.addEventListener("pointerdown", markInteracting);
          pillEl.addEventListener("touchstart", markInteracting, { passive: true });
          pillEl.addEventListener("mousedown", preventMouseFocusLoss);

          const quoteBtn = document.createElement("button");
          quoteBtn.type = "button";
          quoteBtn.className = "chip chip-quote";
          quoteBtn.textContent = "Quote";
          quoteBtn.addEventListener("click", (e) => {
            if (e && typeof e.preventDefault === "function") e.preventDefault();
            if (e && typeof e.stopPropagation === "function") e.stopPropagation();
            applyQuoteAction(false);
          });

          const sep = document.createElement("span");
          sep.className = "sep";
          sep.setAttribute("aria-hidden", "true");

          const cutBtn = document.createElement("button");
          cutBtn.type = "button";
          cutBtn.className = "chip chip-cut";
          cutBtn.textContent = "Cut";
          cutBtn.addEventListener("click", (e) => {
            if (e && typeof e.preventDefault === "function") e.preventDefault();
            if (e && typeof e.stopPropagation === "function") e.stopPropagation();
            applyQuoteAction(true);
          });

          pillEl.appendChild(quoteBtn);
          pillEl.appendChild(sep);
          pillEl.appendChild(cutBtn);
          shadow.appendChild(style);
          shadow.appendChild(pillEl);
        }

        if (!pillHost.isConnected) {
          mount.appendChild(pillHost);
        }
        return pillEl;
      }

      function readSelectionRect(range) {
        if (!range) return null;
        if (typeof range.getBoundingClientRect === "function") {
          const rect = range.getBoundingClientRect();
          if (rect && (rect.width > 0 || rect.height > 0)) {
            return rect;
          }
        }
        if (typeof range.getClientRects === "function") {
          const rects = range.getClientRects();
          for (let i = 0; i < rects.length; i++) {
            const r = rects[i];
            if (r && (r.width > 0 || r.height > 0)) return r;
          }
        }
        return null;
      }

      function isActiveInputSelecting() {
        const el = document.activeElement;
        if (!el) return false;
        const tag = el.tagName ? String(el.tagName).toUpperCase() : "";
        if (tag === "INPUT" || tag === "TEXTAREA") {
          const start = el.selectionStart;
          const end = el.selectionEnd;
          if (typeof start === "number" && typeof end === "number" && end > start) {
            return true;
          }
        }
        return false;
      }

      function updateSelectionPill() {
        selectionTimer = null;
        if (pillInteracting) return;

        try {
          if (!hasEnabledNoteTextarea()) {
            hidePill();
            return;
          }
          if (isActiveInputSelecting()) {
            hidePill();
            return;
          }
          const sel = window.getSelection();
          if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
            hidePill();
            return;
          }
          const range = sel.getRangeAt(0);
          if (
            isEditableNode(sel.anchorNode) ||
            isEditableNode(sel.focusNode) ||
            isEditableNode(range.commonAncestorContainer) ||
            isInsidePill(sel.anchorNode) ||
            isInsidePill(sel.focusNode)
          ) {
            hidePill();
            return;
          }

          const raw = sel.toString();
          const text = raw.replace(/\r\n?/g, "\n").trim();
          if (text.length < MIN_QUOTE_LEN || text.length > MAX_QUOTE_LEN) {
            hidePill();
            return;
          }

          const rect = readSelectionRect(range);
          const vw = window.innerWidth || 0;
          const vh = window.innerHeight || 0;
          if (
            !rect ||
            vw <= 0 ||
            vh <= 0 ||
            rect.bottom < 0 ||
            rect.top > vh ||
            rect.right < 0 ||
            rect.left > vw
          ) {
            hidePill();
            return;
          }

          const pill = ensurePill();
          if (!pill) return;

          activeSelection = {
            text,
            anchorNode: sel.anchorNode || range.commonAncestorContainer,
            rect: {
              top: rect.top,
              bottom: rect.bottom,
              left: rect.left,
              right: rect.right,
              width: rect.width,
              height: rect.height
            }
          };

          pill.style.visibility = "hidden";
          pill.style.display = "inline-flex";

          const pillW = pill.offsetWidth || 126;
          const pillH = pill.offsetHeight || 38;
          const margin = 10;
          const gap = 10;

          let left = rect.left + rect.width / 2 - pillW / 2;
          left = Math.max(margin, Math.min(vw - pillW - margin, left));

          let top = rect.top - pillH - gap;
          if (top < margin) {
            top = rect.bottom + gap;
          }
          top = Math.max(margin, Math.min(vh - pillH - margin, top));

          pill.style.left = Math.round(left) + "px";
          pill.style.top = Math.round(top) + "px";
          pill.style.visibility = "visible";
        } catch (_) {
          hidePill();
        }
      }

      function scheduleSelectionUpdate(e) {
        if (pillInteracting) return;
        if (e && pillHost && e.target === pillHost) return;
        if (!hasEnabledNoteTextarea()) {
          hidePill();
          return;
        }
        if (selectionTimer !== null) clearTimeout(selectionTimer);
        selectionTimer = setTimeout(updateSelectionPill, DEBOUNCE_MS);
      }

      document.addEventListener("selectionchange", () => {
        if (pillInteracting) return;
        if (!hasEnabledNoteTextarea()) {
          hidePill();
          return;
        }
        try {
          const sel = window.getSelection();
          if (!sel || sel.isCollapsed || sel.toString().trim().length < MIN_QUOTE_LEN) {
            hidePill();
            return;
          }
        } catch (_) {}
        scheduleSelectionUpdate();
      });

      document.addEventListener("pointerup", scheduleSelectionUpdate, { passive: true });
      document.addEventListener("touchend", scheduleSelectionUpdate, { passive: true });
      window.addEventListener("scroll", hidePill, { capture: true, passive: true });
      window.addEventListener("resize", hidePill, { passive: true });
      window.addEventListener("pagehide", hidePill, { passive: true });

      window.__skiffHideQuotePill = hidePill;
    })();
    """#
}

/// Weak trampoline preventing `WKUserContentController` from creating a retain cycle with
/// `SurfaceWebSlot`.
@MainActor
private final class WeakScriptMessageHandler: NSObject, WKScriptMessageHandler {
    private weak var target: (any WKScriptMessageHandler)?

    init(target: any WKScriptMessageHandler) {
        self.target = target
    }

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) {
        target?.userContentController(userContentController, didReceive: message)
    }
}

/// Weak reply trampoline preventing `WKUserContentController` from creating a retain cycle with
/// `SurfaceWebSlot` for `WKScriptMessageHandlerWithReply` channels.
@MainActor
private final class WeakScriptMessageHandlerWithReply: NSObject, WKScriptMessageHandlerWithReply {
    private weak var target: (any WKScriptMessageHandlerWithReply)?

    init(target: any WKScriptMessageHandlerWithReply) {
        self.target = target
    }

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage,
        replyHandler: @escaping @MainActor (Any?, String?) -> Void
    ) {
        guard let target else {
            replyHandler(["ok": false, "reason": "closed"], nil)
            return
        }
        target.userContentController(
            userContentController,
            didReceive: message,
            replyHandler: replyHandler)
    }
}

/// Algebraic lifecycle of a `SurfacePage`'s main-frame load.
///
/// Replaces independent `isLoading`, `estimatedProgress`, and `lastLoadError` fields so
/// impossible combinations (e.g. loading + failed, or stale errors after a commit) are
/// unrepresentable.
enum SurfaceLoadState: Equatable, Sendable {
    case idle
    case loading(progress: Double)
    case retrying(attempt: Int)
    case loaded
    case failed(String)

    var progress: Double? {
        switch self {
        case .loading(let value) where value > 0 && value < 1:
            value
        case .retrying:
            0.25
        case .idle, .loading, .loaded, .failed:
            nil
        }
    }

    var failureMessage: String? {
        if case .failed(let message) = self {
            return message
        }
        return nil
    }
}

/// Bounded retry schedule for transient local loopback / `*.localhost` load blips
/// (e.g. QUIC tunnel re-establishing right after iPad wake).
enum SurfaceRetryPolicy {
    static let backoffDurations: [Duration] = [.milliseconds(300), .milliseconds(900)]
    static let maxAttempts = backoffDurations.count

    private static let transientURLErrorCodes: Set<Int> = [
        NSURLErrorCannotConnectToHost,
        NSURLErrorNetworkConnectionLost,
        NSURLErrorTimedOut,
        NSURLErrorNotConnectedToInternet,
        NSURLErrorCannotFindHost,
        NSURLErrorDNSLookupFailed,
        NSURLErrorSecureConnectionFailed,
    ]

    static func retryDelay(for error: NSError, url: URL?, priorAttempts: Int) -> Duration? {
        guard priorAttempts >= 0, priorAttempts < maxAttempts else { return nil }
        guard let url, SurfaceURLPolicy.isLocalSurfaceHost(url.host()) else { return nil }
        guard error.domain == NSURLErrorDomain,
            transientURLErrorCodes.contains(error.code)
        else { return nil }
        return backoffDurations[priorAttempts]
    }
}

/// Observable metadata for one opened page in the surface's bounded recent-page list.
@MainActor
@Observable
final class SurfacePage: Identifiable {
    let id = UUID()
    let initialURL: URL
    var currentURL: URL
    var title: String = ""
    var canGoBack: Bool = false
    var canGoForward: Bool = false
    var loadState: SurfaceLoadState = .idle
    var replyTarget: UInt64?
    var originTitle: String?

    init(url: URL, replyTarget: UInt64? = nil, originTitle: String? = nil) {
        self.initialURL = url
        self.currentURL = url
        self.replyTarget = replyTarget
        self.originTitle = originTitle
    }

    var displayTitle: String {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            return trimmed
        }
        return Self.fallbackTitle(for: currentURL)
    }

    static func fallbackTitle(for url: URL) -> String {
        let last = url.lastPathComponent
        if !last.isEmpty && last != "/" {
            return last
        }
        if let host = url.host(), !host.isEmpty {
            if let port = url.port {
                return "\(host):\(port)"
            }
            return host
        }
        return url.absoluteString
    }
}

/// One live, cached `WKWebView` paired with its delegates, KVO observers, and surface bridge.
@MainActor
private final class SurfaceWebSlot: NSObject, WKNavigationDelegate, WKUIDelegate,
    WKScriptMessageHandler, WKScriptMessageHandlerWithReply
{
    let page: SurfacePage
    let webView: WKWebView
    private let onCommit:
        @MainActor (String, Bool) -> (ok: Bool, reason: String?, finalize: (@MainActor () -> Void)?)
    private let onToast: @MainActor (String) -> Void
    private let onOpenExternal: @MainActor (URL) -> Void
    private var observations: [NSKeyValueObservation] = []
    private var visible = false
    private var recovery = SurfaceRecovery.none
    private var retryTask: Task<Void, Never>?
    private var retryAttempt = 0
    private var tornDown = false

    init(
        page: SurfacePage,
        onCommit: @escaping @MainActor (String, Bool) -> (
            ok: Bool, reason: String?, finalize: (@MainActor () -> Void)?
        ),
        onToast: @escaping @MainActor (String) -> Void,
        onOpenExternal: @escaping @MainActor (URL) -> Void
    ) {
        self.page = page
        self.onCommit = onCommit
        self.onToast = onToast
        self.onOpenExternal = onOpenExternal

        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .default()
        configuration.allowsInlineMediaPlayback = true
        configuration.defaultWebpagePreferences.allowsContentJavaScript = true

        let script = WKUserScript(
            source: SurfaceBridge.userScriptSource,
            injectionTime: .atDocumentStart,
            forMainFrameOnly: false)
        configuration.userContentController.addUserScript(script)

        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.allowsBackForwardNavigationGestures = true
        webView.backgroundColor = UIColor(white: 0.08, alpha: 1)
        webView.underPageBackgroundColor = UIColor(white: 0.08, alpha: 1)
        webView.scrollView.contentInsetAdjustmentBehavior = .automatic
        #if DEBUG
            webView.isInspectable = true
        #endif
        self.webView = webView

        super.init()

        let weakReplyHandler = WeakScriptMessageHandlerWithReply(target: self)
        webView.configuration.userContentController.addScriptMessageHandler(
            weakReplyHandler,
            contentWorld: .page,
            name: SurfaceBridge.commitHandlerName)
        let weakHandler = WeakScriptMessageHandler(target: self)
        webView.configuration.userContentController.add(
            weakHandler, name: SurfaceBridge.toastHandlerName)
        webView.navigationDelegate = self
        webView.uiDelegate = self
        installObservers()
    }

    isolated deinit {
        teardown()
    }

    func load(_ url: URL) {
        cancelRecovery()
        page.currentURL = url
        page.loadState = .loading(progress: 0)
        webView.load(URLRequest(url: url))
    }

    func reload() {
        cancelRecovery()
        page.loadState = .loading(progress: 0)
        if webView.url != nil {
            webView.reload()
        } else {
            webView.load(URLRequest(url: page.currentURL))
        }
    }

    func teardown() {
        guard !tornDown else { return }
        tornDown = true
        cancelRecovery()
        observations.removeAll()
        webView.stopLoading()
        webView.navigationDelegate = nil
        webView.uiDelegate = nil
        webView.configuration.userContentController.removeAllScriptMessageHandlers()
        webView.configuration.userContentController.removeAllUserScripts()
        webView.removeFromSuperview()
    }

    func cancelRecovery() {
        retryTask?.cancel()
        retryTask = nil
        recovery = .none
        retryAttempt = 0
    }

    func setVisible(_ visible: Bool) {
        guard self.visible != visible else { return }
        self.visible = visible
        updateRecovery()
    }

    private func updateRecovery() {
        retryTask?.cancel()
        retryTask = nil
        guard !tornDown else { return }
        switch recovery.next(visible: visible) {
        case nil:
            return
        case .reload:
            reload()
        case .load(let url):
            webView.load(URLRequest(url: url))
        case .wait(let deadline):
            retryTask = Task { [weak self] in
                try? await Task.sleep(until: deadline, clock: .continuous)
                guard !Task.isCancelled, let self else { return }
                self.retryTask = nil
                self.updateRecovery()
            }
        }
    }

    private func installObservers() {
        let notify: @Sendable (WKWebView, Any) -> Void = { [weak self] _, _ in
            Task { @MainActor [weak self] in
                self?.syncFromWebView()
            }
        }
        observations = [
            webView.observe(\.title, options: [.new]) { w, c in notify(w, c) },
            webView.observe(\.url, options: [.new]) { w, c in notify(w, c) },
            webView.observe(\.canGoBack, options: [.new]) { w, c in notify(w, c) },
            webView.observe(\.canGoForward, options: [.new]) { w, c in notify(w, c) },
            webView.observe(\.isLoading, options: [.new]) { w, c in notify(w, c) },
            webView.observe(\.estimatedProgress, options: [.new]) { w, c in notify(w, c) },
        ]
    }

    private func syncFromWebView() {
        guard !tornDown else { return }
        let title = webView.title ?? ""
        if page.title != title {
            page.title = title
        }
        if let url = webView.url, page.currentURL != url {
            page.currentURL = url
        }
        if page.canGoBack != webView.canGoBack {
            page.canGoBack = webView.canGoBack
        }
        if page.canGoForward != webView.canGoForward {
            page.canGoForward = webView.canGoForward
        }
        if webView.isLoading {
            switch page.loadState {
            case .retrying:
                break
            case .idle, .loading, .loaded, .failed:
                let next = SurfaceLoadState.loading(progress: webView.estimatedProgress)
                if page.loadState != next {
                    page.loadState = next
                }
            }
        }
    }

    // MARK: WKScriptMessageHandlerWithReply

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage,
        replyHandler: @escaping @MainActor (Any?, String?) -> Void
    ) {
        guard !tornDown else {
            replyHandler(["ok": false, "reason": "closed"], nil)
            return
        }
        guard message.name == SurfaceBridge.commitHandlerName else {
            replyHandler(["ok": false, "reason": "unsupported"], nil)
            return
        }
        guard SurfaceURLPolicy.isLocalCommitOrigin(
            isMainFrame: message.frameInfo.isMainFrame,
            securityOriginHost: message.frameInfo.securityOrigin.host,
            requestURL: message.frameInfo.request.url,
            webViewURL: webView.url)
        else {
            replyHandler(["ok": false, "reason": "origin"], nil)
            return
        }
        let text: String
        let submit: Bool
        if let raw = message.body as? String {
            text = raw
            submit = true
        } else if let payload = message.body as? [String: Any] {
            text = (payload["text"] as? String) ?? ""
            if let explicitSubmit = payload["submit"] as? Bool {
                submit = explicitSubmit
            } else if let numberSubmit = payload["submit"] as? NSNumber {
                submit = numberSubmit.boolValue
            } else {
                submit = true
            }
        } else {
            replyHandler(["ok": false, "reason": "invalid"], nil)
            return
        }
        let result = onCommit(text, submit)
        var reply: [String: Any] = ["ok": result.ok]
        if let reason = result.reason {
            reply["reason"] = reason
        }
        // Deliver the JS promise reply BEFORE `finalize()` evicts the slot and tears down
        // script message handlers on `webView`.
        replyHandler(reply, nil)
        result.finalize?()
    }

    // MARK: WKScriptMessageHandler

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) {
        guard !tornDown else { return }
        guard message.name == SurfaceBridge.toastHandlerName else { return }
        if let text = message.body as? String {
            deliverToast(text)
        } else if let payload = message.body as? [String: Any],
            let text = payload["text"] as? String
        {
            deliverToast(text)
        }
    }

    private func deliverToast(_ raw: String) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        onToast(String(trimmed.prefix(80)))
    }

    // MARK: WKNavigationDelegate

    func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
    ) {
        if navigationAction.navigationType == .linkActivated,
            let url = navigationAction.request.url
        {
            if SurfaceURLPolicy.shouldOpenExternally(url) {
                onOpenExternal(url)
                decisionHandler(.cancel)
                return
            }
            // Keep target="_blank" links to localhost inside the same surface webview.
            if navigationAction.targetFrame == nil {
                cancelRecovery()
                webView.load(navigationAction.request)
                decisionHandler(.cancel)
                return
            }
        }
        decisionHandler(.allow)
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        if recovery != .none {
            // A new navigation supersedes deferred work. A dispatched retry has
            // already consumed its pending action and keeps its attempt count.
            cancelRecovery()
        }
        if retryAttempt == 0 { page.loadState = .loading(progress: webView.estimatedProgress) }
        syncFromWebView()
    }

    func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
        cancelRecovery()
        page.loadState = .loading(progress: webView.estimatedProgress)
        syncFromWebView()
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        cancelRecovery()
        page.loadState = .loaded
        syncFromWebView()
    }

    func webView(
        _ webView: WKWebView,
        didFailProvisionalNavigation navigation: WKNavigation!,
        withError error: any Error
    ) {
        handleLoadError(error)
    }

    func webView(
        _ webView: WKWebView,
        didFail navigation: WKNavigation!,
        withError error: any Error
    ) {
        handleLoadError(error)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        guard !tornDown else { return }
        recovery.processTerminated()
        updateRecovery()
    }

    private func handleLoadError(_ error: any Error) {
        guard !tornDown else { return }
        let nsError = error as NSError
        if nsError.domain == NSURLErrorDomain, nsError.code == NSURLErrorCancelled {
            if !webView.isLoading, case .loading = page.loadState {
                page.loadState = webView.url != nil ? .loaded : .idle
            }
            return
        }
        // WebKit frame-load interrupted when handing off an external link or download.
        if nsError.domain == "WebKitErrorDomain", nsError.code == 102 {
            if !webView.isLoading, case .loading = page.loadState {
                page.loadState = webView.url != nil ? .loaded : .idle
            }
            return
        }

        let failingURL =
            (nsError.userInfo[NSURLErrorFailingURLErrorKey] as? URL)
            ?? webView.url
            ?? page.currentURL
        if let delay = SurfaceRetryPolicy.retryDelay(
            for: nsError,
            url: failingURL,
            priorAttempts: retryAttempt)
        {
            let nextAttempt = retryAttempt + 1
            retryAttempt = nextAttempt
            page.loadState = .retrying(attempt: nextAttempt)
            recovery = .retry(failingURL, at: ContinuousClock.now.advanced(by: delay))
            updateRecovery()
            syncFromWebView()
            return
        }

        cancelRecovery()
        page.loadState = .failed(error.localizedDescription)
        syncFromWebView()
    }

    // MARK: WKUIDelegate

    func webView(
        _ webView: WKWebView,
        createWebViewWith configuration: WKWebViewConfiguration,
        for navigationAction: WKNavigationAction,
        windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        if let url = navigationAction.request.url {
            if SurfaceURLPolicy.shouldOpenExternally(url) {
                onOpenExternal(url)
            } else {
                cancelRecovery()
                webView.load(navigationAction.request)
            }
        }
        return nil
    }
}

/// Representation-first state owner for the in-app web surface, page history, live `WKWebView`
/// LRU cache, direct commit delivery, and native Red-Pen markup.
@MainActor
@Observable
final class SurfaceState {
    /// Maximum deduplicated recent pages kept in the switcher menu.
    static let maxPages = 8
    /// Maximum live `WKWebView` instances kept warm in memory (LRU eviction beyond this).
    static let maxLiveWebViews = 4
    /// Visibility duration of standard floating glass toasts (`"Sent to desktop"`, etc.).
    static let toastDuration: Duration = .milliseconds(1200)
    /// Extended visibility duration for error toasts (`"Desktop disconnected — not sent"`).
    static let errorToastDuration: Duration = .milliseconds(2200)

    private(set) var presentation: SurfacePresentation = .hidden
    private(set) var pages: [SurfacePage] = []
    private(set) var activePageID: SurfacePage.ID?
    private(set) var toastMessage: String?
    private(set) var toastIsError: Bool = false
    private(set) var markupSession: SurfaceMarkupSession?
    private(set) var isCapturingMarkup: Bool = false

    @ObservationIgnored private var preferredExpanded: SurfaceExpandedStyle = .split(
        fraction: SurfaceLayout.defaultSplitFraction)
    @ObservationIgnored private var lastSplitFraction: CGFloat = SurfaceLayout.defaultSplitFraction
    @ObservationIgnored private var slots: [SurfacePage.ID: SurfaceWebSlot] = [:]
    @ObservationIgnored private var slotLRU: [SurfacePage.ID] = []
    @ObservationIgnored private let onDeliverText: @MainActor (String, Bool, UInt64?) -> Bool
    @ObservationIgnored private let onDeliverPNG: @MainActor (Data, Bool, UInt64?) -> Bool
    @ObservationIgnored private let onOpenExternal:
        @MainActor (URL, @escaping @MainActor (Bool) -> Void) -> Void
    @ObservationIgnored private var toastTask: Task<Void, Never>?
    @ObservationIgnored private var markupCaptureTask: Task<Void, Never>?
    @ObservationIgnored private var markupSendTask: Task<Void, Never>?

    init(
        onDeliverText: @escaping @MainActor (String, Bool, UInt64?) -> Bool,
        onDeliverPNG: @escaping @MainActor (Data, Bool, UInt64?) -> Bool = { _, _, _ in false },
        onOpenExternal: @escaping @MainActor (URL, @escaping @MainActor (Bool) -> Void) -> Void
    ) {
        self.onDeliverText = onDeliverText
        self.onDeliverPNG = onDeliverPNG
        self.onOpenExternal = onOpenExternal
    }

    isolated deinit {
        toastTask?.cancel()
        markupCaptureTask?.cancel()
        markupSendTask?.cancel()
        for slot in slots.values {
            slot.teardown()
        }
    }

    var isMarkingUp: Bool {
        isCapturingMarkup || markupSession != nil
    }

    var activePage: SurfacePage? {
        guard let activePageID else { return pages.first }
        return pages.first(where: { $0.id == activePageID }) ?? pages.first
    }

    var activeWebView: WKWebView? {
        guard let id = activePage?.id else { return nil }
        return slots[id]?.webView
    }

    func setVisiblePage(_ pageID: SurfacePage.ID?) {
        for (id, slot) in slots {
            slot.setVisible(id == pageID)
        }
    }

    var isExpanded: Bool {
        switch presentation {
        case .split, .sheet: true
        case .hidden, .collapsed: false
        }
    }

    func desktopWidth(in containerSize: CGSize) -> CGFloat {
        SurfaceLayout(presentation: presentation, containerSize: containerSize).desktopWidth
    }

    /// Opens or focuses a wire `SurfaceShow` payload, preserving its optional reply target token
    /// and origin title on the page.
    func open(_ show: SurfaceShow) {
        guard let url = show.url.foundationURL else { return }
        open(url, replyTarget: show.target, originTitle: show.origin)
    }

    /// Opens or focuses `url` in the in-app surface without reloading an already-warm page.
    func open(_ url: URL, replyTarget: UInt64? = nil, originTitle: String? = nil) {
        cancelMarkup()
        let page: SurfacePage
        if let existingIndex = pages.firstIndex(where: { $0.currentURL == url })
            ?? pages.firstIndex(where: { $0.initialURL == url })
        {
            page = pages.remove(at: existingIndex)
            page.replyTarget = replyTarget ?? page.replyTarget
            page.originTitle = originTitle ?? page.originTitle
            pages.insert(page, at: 0)
            activePageID = page.id
            if let slot = slots[page.id] {
                touchSlot(page.id)
                // Preserve scroll offset and <textarea> notes when warm and loaded; reload if
                // previously failed or navigated away from `url`.
                if page.loadState.failureMessage != nil
                    || (slot.webView.url != url && page.currentURL != url)
                {
                    slot.load(url)
                }
            } else {
                let slot = createSlot(for: page)
                slot.load(url)
            }
        } else {
            page = SurfacePage(url: url, replyTarget: replyTarget, originTitle: originTitle)
            pages.insert(page, at: 0)
            while pages.count > Self.maxPages {
                let removed = pages.removeLast()
                evictSlot(removed.id)
            }
            activePageID = page.id
            let slot = createSlot(for: page)
            slot.load(url)
        }

        if !isExpanded {
            presentation = expandedPresentation(from: preferredExpanded)
        }
    }

    /// Switches to a page already in history, reusing its live `WKWebView` if still cached.
    func selectPage(_ id: SurfacePage.ID) {
        guard let index = pages.firstIndex(where: { $0.id == id }) else { return }
        cancelMarkup()
        let page = pages.remove(at: index)
        pages.insert(page, at: 0)
        activePageID = page.id
        if slots[page.id] != nil {
            touchSlot(page.id)
        } else {
            let slot = createSlot(for: page)
            slot.load(page.currentURL)
        }
    }

    /// Collapses the drawer to the floating pill without destroying any cached `WKWebView`.
    func collapse() {
        cancelMarkup()
        recordExpandedPreference()
        presentation = pages.isEmpty ? .hidden : .collapsed
    }

    /// Restores the drawer from the floating pill to the user's preferred expanded presentation.
    func restore() {
        guard let page = activePage else {
            presentation = .hidden
            return
        }
        activePageID = page.id
        if slots[page.id] == nil {
            let slot = createSlot(for: page)
            slot.load(page.currentURL)
        } else {
            touchSlot(page.id)
        }
        presentation = expandedPresentation(from: preferredExpanded)
    }

    /// Handles remote `.open(.surface(.dismiss))`: collapses an open drawer to the unobtrusive
    /// pill (preserving unsent notes while giving back full-screen desktop), or hides the pill
    /// if already collapsed.
    func dismiss() {
        switch presentation {
        case .split, .sheet:
            collapse()
        case .collapsed:
            presentation = .hidden
        case .hidden:
            break
        }
    }

    /// Closes the currently active page and tears down its `WKWebView`.
    func closeActivePage() {
        cancelMarkup()
        guard let current = activePage else {
            presentation = .hidden
            return
        }
        evictSlot(current.id)
        pages.removeAll(where: { $0.id == current.id })
        activateNextRemainingPageOrHide()
    }

    /// Closes all pages and releases every cached `WKWebView`.
    func closeAll() {
        cancelMarkup()
        for id in Array(slots.keys) {
            evictSlot(id)
        }
        pages.removeAll()
        activePageID = nil
        presentation = .hidden
    }

    func toggleSplitAndOverlay(in containerSize: CGSize) {
        guard SurfaceLayout.canSplit(in: containerSize) else { return }
        cancelMarkup()
        switch presentation {
        case .split(let fraction):
            lastSplitFraction = SurfaceLayout.clampSplitFraction(fraction)
            preferredExpanded = .sheet
            presentation = .sheet
        case .sheet:
            let fraction = SurfaceLayout.clampSplitFraction(lastSplitFraction)
            preferredExpanded = .split(fraction: fraction)
            presentation = .split(fraction: fraction)
        case .hidden, .collapsed:
            break
        }
    }

    func setSplitFraction(_ fraction: CGFloat) {
        let clamped = SurfaceLayout.clampSplitFraction(fraction)
        lastSplitFraction = clamped
        preferredExpanded = .split(fraction: clamped)
        if case .split = presentation {
            presentation = .split(fraction: clamped)
        }
    }

    func goBack() {
        cancelMarkup()
        guard let id = activePage?.id, let slot = slots[id], slot.webView.canGoBack else { return }
        slot.cancelRecovery()
        slot.webView.goBack()
    }

    func goForward() {
        cancelMarkup()
        guard let id = activePage?.id, let slot = slots[id], slot.webView.canGoForward else { return }
        slot.cancelRecovery()
        slot.webView.goForward()
    }

    func reload() {
        cancelMarkup()
        guard let page = activePage else { return }
        if let slot = slots[page.id] {
            slot.reload()
        } else {
            let slot = createSlot(for: page)
            slot.load(page.currentURL)
        }
    }

    func openExternal(_ url: URL) {
        onOpenExternal(url) { [weak self] accepted in
            if !accepted {
                self?.showToast("Could not open link", isError: true)
            }
        }
    }

    func openActiveInSafari() {
        guard let url = activePage?.currentURL else { return }
        openExternal(url)
    }

    // MARK: Red-Pen Markup

    func toggleMarkupMode() {
        if isMarkingUp {
            cancelMarkup()
        } else {
            _ = beginMarkup()
        }
    }

    @discardableResult
    func beginMarkup() -> Bool {
        guard isExpanded, !isMarkingUp else { return false }
        guard let page = activePage, page.loadState.failureMessage == nil,
            let webView = activeWebView, !webView.bounds.isEmpty
        else {
            return false
        }
        isCapturingMarkup = true
        let capturedPageID = page.id

        markupCaptureTask?.cancel()
        markupCaptureTask = Task { [weak self, weak webView] in
            guard let self, let webView else { return }
            _ = try? await webView.evaluateJavaScript(
                "window.__skiffHideQuotePill && window.__skiffHideQuotePill()")
            guard !Task.isCancelled else { return }
            do {
                let snapshot = try await webView.takeSnapshot(configuration: nil)
                guard !Task.isCancelled else { return }
                guard self.isExpanded, self.activePage?.id == capturedPageID,
                    self.isCapturingMarkup
                else {
                    self.isCapturingMarkup = false
                    return
                }
                self.isCapturingMarkup = false
                withAnimation(.easeOut(duration: 0.16)) {
                    self.markupSession = SurfaceMarkupSession(snapshot: snapshot)
                }
            } catch {
                guard !Task.isCancelled else { return }
                self.isCapturingMarkup = false
            }
        }
        return true
    }

    /// Atomically delivers `text` to the page's bound desktop target (or focused window), returning
    /// a `finalize` closure that closes the active surface and evicts its `WKWebView` after the
    /// caller has delivered its `WKScriptMessageHandlerWithReply` response.
    func prepareCommitActivePage(
        text: String,
        submit: Bool
    ) -> (ok: Bool, reason: String?, finalize: (@MainActor () -> Void)?) {
        guard !text.isEmpty else {
            return (false, "empty", nil)
        }
        let current = activePage
        let target = current?.replyTarget
        let origin = current?.originTitle
        let delivered = onDeliverText(text, submit, target)
        guard delivered else {
            showToast("Desktop disconnected — not sent", isError: true)
            return (false, "disconnected", nil)
        }

        let pageID = current?.id
        let finalize: @MainActor () -> Void = { [weak self] in
            guard let self else { return }
            self.cancelMarkup()
            if let pageID {
                self.evictSlot(pageID)
                self.pages.removeAll(where: { $0.id == pageID })
            }
            self.activateNextRemainingPageOrHide()
            self.showToast(origin.map { "Sent to \($0)" } ?? "Sent to desktop")
        }
        return (true, nil, finalize)
    }

    /// Atomically delivers `text` to the page's bound desktop target (or focused window) and
    /// closes the active surface on success. When disconnected, leaves the page and all unsent
    /// notes untouched.
    func commitActivePage(text: String, submit: Bool) -> (ok: Bool, reason: String?) {
        let result = prepareCommitActivePage(text: text, submit: submit)
        result.finalize?()
        return (result.ok, result.reason)
    }

    func cancelMarkup() {
        markupCaptureTask?.cancel()
        markupCaptureTask = nil
        markupSendTask?.cancel()
        markupSendTask = nil
        isCapturingMarkup = false
        if markupSession != nil {
            withAnimation(.easeIn(duration: 0.14)) {
                markupSession = nil
            }
        }
    }

    func toggleMarkupTool() {
        guard let session = markupSession else { return }
        let next = session.toggleTool()
        showToast(next.toastLabel)
    }

    func sendMarkupImage() {
        guard let session = markupSession, !session.isExporting else { return }
        markupSendTask?.cancel()
        markupSendTask = Task { [weak self, weak session] in
            guard let self, let session else { return }
            let pngData = await session.exportPNG()
            guard !Task.isCancelled, self.markupSession === session else { return }
            self.markupSendTask = nil
            guard let pngData else {
                self.showToast("Could not export image", isError: true)
                return
            }
            let target = self.activePage?.replyTarget
            let origin = self.activePage?.originTitle
            let delivered = self.onDeliverPNG(pngData, false, target)
            guard delivered else {
                self.showToast("Desktop disconnected — not sent", isError: true)
                return
            }
            self.collapse()
            self.showToast(origin.map { "Image sent to \($0)" } ?? "Image sent to desktop")
        }
    }

    // MARK: Private cache & toast management

    func showToast(_ message: String, isError: Bool = false) {
        toastTask?.cancel()
        let duration = isError ? Self.errorToastDuration : Self.toastDuration
        withAnimation(.easeOut(duration: 0.16)) {
            toastIsError = isError
            toastMessage = message
        }
        toastTask = Task { [weak self] in
            try? await Task.sleep(for: duration)
            guard !Task.isCancelled else { return }
            self?.clearToast()
        }
    }

    private func clearToast() {
        withAnimation(.easeIn(duration: 0.2)) {
            toastMessage = nil
            toastIsError = false
        }
    }

    private func recordExpandedPreference() {
        switch presentation {
        case .split(let fraction):
            let clamped = SurfaceLayout.clampSplitFraction(fraction)
            lastSplitFraction = clamped
            preferredExpanded = .split(fraction: clamped)
        case .sheet:
            preferredExpanded = .sheet
        case .hidden, .collapsed:
            break
        }
    }

    private func expandedPresentation(from style: SurfaceExpandedStyle) -> SurfacePresentation {
        switch style {
        case .split(let fraction):
            .split(fraction: SurfaceLayout.clampSplitFraction(fraction))
        case .sheet:
            .sheet
        }
    }

    private func activateNextRemainingPageOrHide() {
        if let next = pages.first {
            activePageID = next.id
            if slots[next.id] == nil {
                let slot = createSlot(for: next)
                slot.load(next.currentURL)
            } else {
                touchSlot(next.id)
            }
        } else {
            recordExpandedPreference()
            activePageID = nil
            presentation = .hidden
        }
    }

    private func createSlot(for page: SurfacePage) -> SurfaceWebSlot {
        if let existing = slots[page.id] {
            touchSlot(page.id)
            return existing
        }
        let pageID = page.id
        let slot = SurfaceWebSlot(
            page: page,
            onCommit: { [weak self] text, submit in
                guard let self, self.isExpanded, self.activePage?.id == pageID else {
                    return (false, "inactive", nil)
                }
                return self.prepareCommitActivePage(text: text, submit: submit)
            },
            onToast: { [weak self] message in
                self?.showToast(message)
            },
            onOpenExternal: { [weak self] url in
                self?.openExternal(url)
            })
        slots[page.id] = slot
        touchSlot(page.id)
        evictOverflowSlots()
        return slot
    }

    private func touchSlot(_ id: SurfacePage.ID) {
        slotLRU.removeAll(where: { $0 == id })
        slotLRU.append(id)
    }

    private func evictOverflowSlots() {
        while slotLRU.count > Self.maxLiveWebViews {
            guard let victim = slotLRU.first(where: { $0 != activePageID }) else { break }
            evictSlot(victim)
        }
    }

    private func evictSlot(_ id: SurfacePage.ID) {
        slotLRU.removeAll(where: { $0 == id })
        if let slot = slots.removeValue(forKey: id) {
            slot.teardown()
        }
    }
}

// MARK: - Live WKWebView UIKit Host

/// Lightweight container view that attaches/swaps cached `WKWebView` instances without
/// installing any custom gesture recognizers (preserving native Apple Pencil Scribble,
/// text selection, and smooth scrolling).
@MainActor
private final class SurfaceWebHostView: UIView {
    private weak var hostedWebView: WKWebView?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = UIColor(white: 0.08, alpha: 1)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("SurfaceWebHostView is constructed programmatically")
    }

    func display(_ webView: WKWebView?) {
        if hostedWebView === webView {
            if let webView, webView.superview !== self {
                attach(webView)
            }
            return
        }
        if let old = hostedWebView, old.superview === self {
            old.removeFromSuperview()
        }
        hostedWebView = webView
        if let webView {
            attach(webView)
        }
    }

    func detachIfOwned() {
        if let current = hostedWebView, current.superview === self {
            current.removeFromSuperview()
        }
        hostedWebView = nil
    }

    private func attach(_ webView: WKWebView) {
        webView.translatesAutoresizingMaskIntoConstraints = false
        addSubview(webView)
        NSLayoutConstraint.activate([
            webView.topAnchor.constraint(equalTo: topAnchor),
            webView.leadingAnchor.constraint(equalTo: leadingAnchor),
            webView.trailingAnchor.constraint(equalTo: trailingAnchor),
            webView.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
    }
}

private struct SurfaceWebContainer: UIViewRepresentable {
    let webView: WKWebView?

    func makeUIView(context: Context) -> SurfaceWebHostView {
        let host = SurfaceWebHostView()
        host.display(webView)
        return host
    }

    func updateUIView(_ host: SurfaceWebHostView, context: Context) {
        host.display(webView)
    }

    static func dismantleUIView(_ host: SurfaceWebHostView, coordinator: Void) {
        host.detachIfOwned()
    }
}

// MARK: - SwiftUI Presentation Layer

/// Reads physical window safe-area insets even when the root scene uses `.ignoresSafeArea()`,
/// so the floating pill and overlay drawer stay clear of rounded corners, Stage Manager chrome,
/// and Dynamic Island / home indicator.
@MainActor
private func resolvedWindowSafeAreaInsets(fallback: EdgeInsets) -> EdgeInsets {
    let windowInsets = UIApplication.shared.connectedScenes
        .compactMap { $0 as? UIWindowScene }
        .first(where: { $0.activationState == .foregroundActive })?
        .windows
        .first(where: \.isKeyWindow)?
        .safeAreaInsets ?? .zero
    return EdgeInsets(
        top: max(fallback.top, windowInsets.top),
        leading: max(fallback.leading, windowInsets.left),
        bottom: max(fallback.bottom, windowInsets.bottom),
        trailing: max(fallback.trailing, windowInsets.right))
}

/// Top-level overlay rendering the collapsed Liquid-Glass pill, side-by-side split pane with
/// draggable divider, or ~88% overlay sheet above the single-lifetime `SkiffScreen`.
struct SurfaceOverlayLayer: View {
    let surface: SurfaceState
    let containerSize: CGSize
    let safeAreaInsets: EdgeInsets

    @Environment(\.scenePhase) private var scenePhase
    @State private var activeDragFraction: CGFloat?

    private var visiblePageID: SurfacePage.ID? {
        scenePhase == .active && surface.isExpanded ? surface.activePage?.id : nil
    }

    var body: some View {
        let layout = SurfaceLayout(
            presentation: surface.presentation,
            containerSize: containerSize,
            activeDragFraction: activeDragFraction)
        let insets = resolvedWindowSafeAreaInsets(fallback: safeAreaInsets)

        ZStack(alignment: .topLeading) {
            switch layout.mode {
            case .hidden:
                EmptyView()

            case .collapsed:
                if let page = surface.activePage {
                    SurfaceCollapsedPill(
                        title: page.displayTitle,
                        pageCount: surface.pages.count,
                        onRestore: { surface.restore() },
                        onClose: { surface.closeAll() }
                    )
                    .padding(.top, max(insets.top, 12) + 6)
                    .padding(.trailing, max(insets.trailing, 12) + 8)
                    .frame(
                        width: containerSize.width,
                        height: containerSize.height,
                        alignment: .topTrailing)
                    .transition(.opacity.combined(with: .scale(scale: 0.92, anchor: .topTrailing)))
                }

            case .split:
                let drawerWidth = layout.splitDrawerWidth
                let seamX = containerSize.width - drawerWidth

                SurfaceDrawerPanel(
                    surface: surface,
                    containerSize: containerSize,
                    isSplit: true,
                    canToggleSplit: layout.canToggleSplit,
                    topInset: insets.top,
                    bottomInset: insets.bottom
                )
                .frame(width: drawerWidth, height: containerSize.height)
                .overlay(alignment: .leading) {
                    Rectangle()
                        .fill(Color.white.opacity(0.14))
                        .frame(width: 0.5)
                        .allowsHitTesting(false)
                }
                .offset(x: seamX, y: 0)

                SurfaceSplitDivider(
                    isDragging: activeDragFraction != nil,
                    containerWidth: containerSize.width,
                    onDragChanged: { fraction in
                        activeDragFraction = fraction
                    },
                    onDragEnded: { fraction in
                        activeDragFraction = nil
                        surface.setSplitFraction(fraction)
                    }
                )
                .frame(width: SurfaceLayout.splitDividerHitWidth, height: containerSize.height)
                .offset(x: seamX - SurfaceLayout.splitDividerHitWidth / 2, y: 0)

            case .sheet:
                let horizontalMargin = max(insets.leading, insets.trailing, 14) * 2
                let verticalMargin = max(insets.top, 14) + max(insets.bottom, 14) + 12
                let cardWidth = max(
                    280,
                    min(
                        containerSize.width - horizontalMargin,
                        round(containerSize.width * SurfaceLayout.sheetWidthFraction)))
                let cardHeight = max(
                    320,
                    min(
                        containerSize.height - verticalMargin,
                        round(containerSize.height * SurfaceLayout.sheetHeightFraction)))

                Color.black.opacity(0.38)
                    .frame(width: containerSize.width, height: containerSize.height)
                    .contentShape(Rectangle())
                    .onTapGesture {
                        surface.collapse()
                    }
                    .transition(.opacity)

                SurfaceDrawerPanel(
                    surface: surface,
                    containerSize: containerSize,
                    isSplit: false,
                    canToggleSplit: layout.canToggleSplit,
                    topInset: 0,
                    bottomInset: 0
                )
                .frame(width: cardWidth, height: cardHeight)
                .clipShape(.rect(cornerRadius: 24, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: 24, style: .continuous)
                        .strokeBorder(Color.white.opacity(0.18), lineWidth: 0.5)
                        .allowsHitTesting(false)
                }
                .shadow(color: .black.opacity(0.45), radius: 28, y: 12)
                .frame(
                    width: containerSize.width,
                    height: containerSize.height,
                    alignment: .center)
                .transition(.opacity.combined(with: .scale(scale: 0.96)))
            }

            if let toast = surface.toastMessage {
                HStack(spacing: 6) {
                    Image(
                        systemName: surface.toastIsError
                            ? "exclamationmark.triangle.fill"
                            : "checkmark.circle.fill"
                    )
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(surface.toastIsError ? .orange : .green)
                    Text(toast)
                        .font(.subheadline.weight(.medium))
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .glassEffect(.regular, in: .capsule)
                .padding(.horizontal, 16)
                .padding(.top, max(insets.top, 12) + 8)
                .frame(
                    width: containerSize.width,
                    height: containerSize.height,
                    alignment: .top)
                .allowsHitTesting(false)
                .transition(.opacity.combined(with: .scale(scale: 0.94)))
            }
        }
        .onChange(of: visiblePageID, initial: true) { _, id in
            surface.setVisiblePage(id)
        }
        .onDisappear { surface.setVisiblePage(nil) }
        .onChange(of: surface.presentation) { _, _ in
            activeDragFraction = nil
        }
        .onChange(of: containerSize) { _, _ in
            activeDragFraction = nil
        }
    }
}

private struct SurfaceCollapsedPill: View {
    let title: String
    let pageCount: Int
    let onRestore: () -> Void
    let onClose: () -> Void

    var body: some View {
        HStack(spacing: 4) {
            Button(action: onRestore) {
                HStack(spacing: 7) {
                    Image(systemName: "doc.text")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Text(title)
                        .font(.subheadline.weight(.medium))
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: 180, alignment: .leading)
                    if pageCount > 1 {
                        Text("\(pageCount)")
                            .font(.caption2.weight(.semibold).monospacedDigit())
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Color.white.opacity(0.14), in: .capsule)
                    }
                }
                .padding(.leading, 14)
                .padding(.trailing, 6)
                .padding(.vertical, 9)
                .contentShape(.capsule)
            }
            .buttonStyle(.plain)

            Button(action: onClose) {
                Image(systemName: "xmark")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(.secondary)
                    .frame(width: 28, height: 28)
                    .contentShape(.circle)
            }
            .buttonStyle(.plain)
            .padding(.trailing, 5)
            .accessibilityLabel("Dismiss \(title)")
        }
        .glassEffect(.regular.interactive(), in: .capsule)
        .accessibilityLabel("Restore \(title)")
    }
}

private struct SurfaceSplitDivider: View {
    let isDragging: Bool
    let containerWidth: CGFloat
    let onDragChanged: (CGFloat) -> Void
    let onDragEnded: (CGFloat) -> Void

    var body: some View {
        ZStack {
            Color.clear
            Capsule(style: .continuous)
                .fill(Color.white.opacity(isDragging ? 0.65 : 0.3))
                .frame(width: isDragging ? 5 : 4, height: isDragging ? 56 : 42)
                .animation(.easeOut(duration: 0.14), value: isDragging)
        }
        .contentShape(Rectangle())
        .gesture(
            DragGesture(
                minimumDistance: 2,
                coordinateSpace: .named(SurfaceLayout.coordinateSpaceName)
            )
            .onChanged { value in
                guard containerWidth > 0 else { return }
                let rawFraction = (containerWidth - value.location.x) / containerWidth
                onDragChanged(SurfaceLayout.clampSplitFraction(rawFraction))
            }
            .onEnded { value in
                guard containerWidth > 0 else { return }
                let rawFraction = (containerWidth - value.location.x) / containerWidth
                onDragEnded(SurfaceLayout.clampSplitFraction(rawFraction))
            }
        )
        .accessibilityLabel("Resize split pane")
    }
}

private struct SurfaceDrawerPanel: View {
    let surface: SurfaceState
    let containerSize: CGSize
    let isSplit: Bool
    let canToggleSplit: Bool
    let topInset: CGFloat
    let bottomInset: CGFloat

    var body: some View {
        VStack(spacing: 0) {
            if let page = surface.activePage {
                SurfaceToolbar(
                    surface: surface,
                    page: page,
                    containerSize: containerSize,
                    isSplit: isSplit,
                    canToggleSplit: canToggleSplit,
                    topInset: topInset)
            }

            ZStack(alignment: .top) {
                SurfaceWebContainer(webView: surface.activeWebView)

                if let markupSession = surface.markupSession {
                    SurfaceMarkupOverlay(
                        session: markupSession,
                        bottomInset: bottomInset,
                        onToggleTool: { surface.toggleMarkupTool() },
                        onCancel: { surface.cancelMarkup() },
                        onSendImage: { surface.sendMarkupImage() })
                }

                if let error = surface.activePage?.loadState.failureMessage {
                    SurfaceLoadErrorOverlay(
                        message: error,
                        onReload: { surface.reload() },
                        onOpenInSafari: { surface.openActiveInSafari() },
                        onClose: { surface.closeActivePage() })
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(Color(uiColor: UIColor(white: 0.08, alpha: 1)))
    }
}

private struct SurfaceToolbar: View {
    let surface: SurfaceState
    let page: SurfacePage
    let containerSize: CGSize
    let isSplit: Bool
    let canToggleSplit: Bool
    let topInset: CGFloat

    var body: some View {
        VStack(spacing: 0) {
            GlassEffectContainer(spacing: 6) {
                HStack(spacing: 6) {
                    // Title menu folds recent pages + browser actions cleanly out of the bar.
                    titleMenu
                        .frame(maxWidth: .infinity, alignment: .leading)

                    HStack(spacing: 2) {
                        toolbarIconButton(
                            systemName: "pencil.tip",
                            label: surface.isMarkingUp ? "Exit Red-Pen Markup" : "Red-Pen Markup",
                            active: surface.isMarkingUp,
                            disabled: surface.activeWebView == nil
                                || page.loadState.failureMessage != nil,
                            action: { surface.toggleMarkupMode() })
                        toolbarIconButton(
                            systemName: isSplit ? "chevron.right.2" : "chevron.down",
                            label: "Collapse to pill",
                            action: { surface.collapse() })
                        toolbarIconButton(
                            systemName: "xmark",
                            label: "Close page",
                            action: { surface.closeActivePage() })
                    }
                }
                .padding(.horizontal, 10)
                .padding(.top, max(topInset, 8))
                .padding(.bottom, 8)
            }

            // Subtle loading progress bar / hairline divider
            ZStack(alignment: .leading) {
                Rectangle()
                    .fill(Color.white.opacity(0.1))
                    .frame(height: 0.5)
                if let progress = page.loadState.progress {
                    GeometryReader { proxy in
                        Rectangle()
                            .fill(Color.accentColor)
                            .frame(
                                width: max(12, proxy.size.width * progress),
                                height: 2)
                            .animation(.easeOut(duration: 0.12), value: progress)
                    }
                    .frame(height: 2)
                }
            }
            .frame(height: 2)
        }
        .glassEffect(.regular, in: .rect)
    }

    @ViewBuilder
    private var titleMenu: some View {
        Menu {
            if surface.pages.count > 1 {
                Section("Pages") {
                    ForEach(surface.pages) { item in
                        Button {
                            surface.selectPage(item.id)
                        } label: {
                            if item.id == page.id {
                                Label(item.displayTitle, systemImage: "checkmark")
                            } else {
                                Text(item.displayTitle)
                            }
                            if let origin = item.originTitle {
                                Text(origin)
                            }
                        }
                    }
                }
            }
            Section {
                if page.canGoBack {
                    Button("Back", systemImage: "chevron.left") { surface.goBack() }
                }
                if page.canGoForward {
                    Button("Forward", systemImage: "chevron.right") { surface.goForward() }
                }
                Button("Reload", systemImage: "arrow.clockwise") { surface.reload() }
                if canToggleSplit {
                    Button(
                        isSplit ? "Switch to Overlay" : "Switch to Split View",
                        systemImage: isSplit ? "rectangle.on.rectangle" : "rectangle.split.2x1"
                    ) {
                        surface.toggleSplitAndOverlay(in: containerSize)
                    }
                }
                Button("Open in Safari", systemImage: "safari") {
                    surface.openActiveInSafari()
                }
            }
        } label: {
            HStack(spacing: 5) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(page.displayTitle)
                        .font(.headline).tracking(-0.35)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if let origin = page.originTitle {
                        HStack(spacing: 3) {
                            if page.replyTarget != nil {
                                Image(systemName: "arrow.turn.up.left")
                                    .font(.system(size: 9, weight: .semibold))
                            }
                            Text(origin)
                                .font(.caption2)
                                .lineLimit(1)
                                .truncationMode(.tail)
                        }
                        .foregroundStyle(.secondary)
                    }
                }
                Image(systemName: "chevron.down")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, page.originTitle == nil ? 5 : 3)
            .contentShape(.rect(cornerRadius: 10))
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private func toolbarIconButton(
        systemName: String,
        label: String,
        active: Bool = false,
        disabled: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.subheadline.weight(active ? .semibold : .medium))
                .frame(width: 32, height: 32)
                .background(
                    active ? Color.red.opacity(0.18) : Color.clear,
                    in: .circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .foregroundStyle(
            disabled
                ? AnyShapeStyle(.tertiary)
                : (active ? AnyShapeStyle(Color.red) : AnyShapeStyle(.primary)))
        .disabled(disabled)
        .accessibilityLabel(label)
    }
}

private struct SurfaceLoadErrorOverlay: View {
    let message: String
    let onReload: () -> Void
    let onOpenInSafari: () -> Void
    let onClose: () -> Void

    var body: some View {
        GlassEffectContainer(spacing: 16) {
            VStack(spacing: 16) {
                VStack(spacing: 8) {
                    Text("Page unavailable")
                        .font(.title2.bold()).tracking(-0.5)
                    Text(message)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }
                .padding(.horizontal, 22)
                .padding(.vertical, 18)
                .glassEffect(.regular, in: .rect(cornerRadius: 22))
                .frame(maxWidth: 360)

                AdaptiveActions {
                    Button("Reload", action: onReload).buttonStyle(.glassProminent)
                    Button("Open in Safari", action: onOpenInSafari).buttonStyle(.glass)
                    Button("Close", action: onClose).buttonStyle(.glass)
                }
            }
            .padding(24)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
