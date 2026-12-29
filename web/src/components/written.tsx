import DOMPurify from "dompurify";
import { useMemo } from "react";

// An instance of its own, so the hook applies only to text rendered here.
const purify = DOMPurify();

purify.addHook("afterSanitizeAttributes", (node) => {
  if (node.tagName === "A") {
    // The shell opens `_blank` links in the browser. Any other link would load
    // its page inside the Steward window, which has no back button.
    node.setAttribute("target", "_blank");
    node.setAttribute("rel", "noreferrer");
  }
});

/**
 * A comment or description, as the HTML GitHub rendered it to.
 *
 * GitHub sanitizes this HTML before sending it. It is sanitized again here
 * because any GitHub account can write it, and this page holds the backend's
 * token.
 */
export function Written({ html }: { html: string }) {
  const clean = useMemo(
    () =>
      purify.sanitize(html, {
        USE_PROFILES: { html: true },
        FORBID_TAGS: ["style", "form"],
        // GitHub's class names mean nothing without its stylesheet, but
        // Tailwind would style the ones it also defines.
        FORBID_ATTR: ["style", "class", "id"],
      }),
    [html],
  );
  return (
    <div className="written" dangerouslySetInnerHTML={{ __html: clean }} />
  );
}
