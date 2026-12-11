/**
 * The font stack the layout gate (#345) and the screenshot suite measure with.
 *
 * Text width decides most of what those tests check, so they wait for the
 * faces the window itself bundles: IBM Plex Sans and IBM Plex Mono at 400 and
 * 500, loaded by `styles/main.css` from the `@fontsource` packages. The test
 * imports that sheet, so nothing here installs a font; this only waits until
 * the faces are usable, because text measured before then has no width at all.
 */
export async function useLayoutFonts(): Promise<void> {
  await loadFonts();
}

/** A font that fails its first fetch is never retried, and text then has no
 *  width at all; so ask until it answers. */
async function loadFonts() {
  for (const family of ["IBM Plex Sans", "IBM Plex Mono"]) {
    for (const weight of [400, 500]) {
      for (let attempt = 0; attempt < 10; attempt++) {
        try {
          if ((await document.fonts.load(`${weight} 14px "${family}"`)).length > 0) break;
        } catch {
          // retried below
        }
        if (attempt === 9) throw new Error(`the font "${family}" ${weight} did not load`);
        await new Promise((r) => setTimeout(r, 100));
      }
    }
  }
  await document.fonts.ready;
}
