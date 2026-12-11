/**
 * The library list's grid, shared by `Library.svelte` and the layout gate so
 * the gate measures the grid the app renders. One list grid, every row a
 * subgrid of it: result, champion with spells and runes, score, items,
 * versus, slack and menu.
 */
export const LIST_CLASS =
  "vod-list grid grid-cols-[minmax(--spacing(28),max-content)_auto_--spacing(28)_auto_minmax(0,max-content)_minmax(0,1fr)_auto] gap-x-3 gap-y-2";
