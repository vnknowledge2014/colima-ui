/* ColimaUI opening-film scroll scene (Taste Skill stage.js contract).
 * Readable on frame 0: headline, supporting line, CTAs, and Apple-style
 * launch film frame are all visible at progress 0. As the visitor scrolls,
 * the cinema frame expands gently to widescreen focus while chapter cues
 * settle in. Reduced motion, no-JS, and phones rest cleanly at finished state.
 */
(() => {
  "use strict";

  window.Scenes = window.Scenes || {};

  window.Scenes["opening-film"] = (root, opts = {}) =>
    window.Stage.scene(root, {
      hold: opts.hold ?? 0.9,
      scrub: opts.scrub ?? 0.45,
      phone: "rest",
      beats: 5,
      build(tl, ctx) {
        const frame = ctx.root.querySelector(".film-theater");
        const header = ctx.root.querySelector(".hero-copy");
        const metrics = ctx.root.querySelector(".hero-metrics");
        const rail = ctx.root.querySelector(".film-chapters");

        if (frame) {
          tl.fromTo(
            frame,
            { scale: 0.95, y: 6 },
            { scale: 1.0, y: 0, duration: 0.65, ease: "power2.out" },
            0
          );
          tl.to(frame, { scale: 1.0, duration: 0.35, ease: "none" }, 0.65);
        }

        if (header) {
          tl.fromTo(
            header,
            { y: 0, opacity: 1 },
            { y: -4, opacity: 0.96, duration: 0.65, ease: "none" },
            0
          );
        }

        if (metrics) {
          tl.fromTo(
            metrics,
            { y: 0 },
            { y: -4, duration: 0.7, ease: "none" },
            0
          );
        }

        if (rail) {
          tl.fromTo(
            rail,
            { y: 6, opacity: 0.9 },
            { y: 0, opacity: 1, duration: 0.45, ease: "power2.out" },
            0.1
          );
        }
      },
    });
})();
