<!-- A `Select` with a few options, for the layout test. Not part of the app. -->

<script lang="ts">
import Select from "./Select.svelte";

let { value = $bindable("b"), onchange }: { value?: string; onchange?: () => void } = $props();
</script>

<Select aria-label="Pick" bind:value {onchange}>
  <option value="a">Apple</option>
  <option value="b">Banana</option>
  <option value="c">Cherry</option>
  <option value="d">Damson</option>
</Select>
