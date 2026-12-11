/**
 * Each tint name as the full `var()` it stands for.
 *
 * **Written out, never built from the name.** Tailwind emits a theme variable
 * only when some source file names it in full, so a `var(--color-${tint})`
 * assembled at run time would leave `--color-team-blue` out of the build. This
 * table is the one place the names appear.
 */

import type { TintKey } from "../timeline/markers";

export const TINT: Record<TintKey, string> = {
  "team-blue": "var(--color-team-blue)",
  "team-red": "var(--color-team-red)",
  "text-2": "var(--color-text-2)",
  muted: "var(--color-muted)",
};
