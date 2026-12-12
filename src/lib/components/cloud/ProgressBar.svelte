<!--
  How much of one upload has gone. DESIGN.md's Bars draw a share of a maximum;
  this is that bar for a single recording. The fill is `text-2` while bytes are
  moving and `muted` while the row waits. The figure beside it carries the
  information, so the bar is hidden from a screen reader.
-->

<script lang="ts">
interface Props {
  /** 0 to 100. */
  percent: number;
  /** Bytes are moving. */
  active: boolean;
}

const { percent, active }: Props = $props();
</script>

<span class="block h-1 w-full rounded-full bg-raised" aria-hidden="true">
  <span
    class="block h-1 rounded-full {active ? 'bg-text-2' : 'bg-muted'}"
    style:width="{percent}%"
  ></span>
</span>
