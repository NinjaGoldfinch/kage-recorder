<!--
  A marker's or a note's icon, by key.

  The two style tables (`timeline/markers.ts`, `review/notes.ts`) are plain
  data, so their tests import no Svelte; this is where a key becomes a lucide
  component, imported one by one so the bundle carries only these.
-->

<script lang="ts">
import Bug from "@lucide/svelte/icons/bug";
import Castle from "@lucide/svelte/icons/castle";
import Check from "@lucide/svelte/icons/check";
import CircleDot from "@lucide/svelte/icons/circle-dot";
import CircleQuestionMark from "@lucide/svelte/icons/circle-question-mark";
import Crown from "@lucide/svelte/icons/crown";
import Droplet from "@lucide/svelte/icons/droplet";
import Eye from "@lucide/svelte/icons/eye";
import Flame from "@lucide/svelte/icons/flame";
import Gem from "@lucide/svelte/icons/gem";
import Handshake from "@lucide/svelte/icons/handshake";
import Lightbulb from "@lucide/svelte/icons/lightbulb";
import Pencil from "@lucide/svelte/icons/pencil";
import Pin from "@lucide/svelte/icons/pin";
import Skull from "@lucide/svelte/icons/skull";
import Star from "@lucide/svelte/icons/star";
import Swords from "@lucide/svelte/icons/swords";
import X from "@lucide/svelte/icons/x";
import Zap from "@lucide/svelte/icons/zap";
import type { Component } from "svelte";
import type { IconKey } from "../../timeline/markers";

interface Props {
  name: IconKey;
  size?: number;
  class?: string;
}

const { name, size = 16, class: extra = "" }: Props = $props();

const ICONS: Record<
  IconKey,
  Component<{
    size?: number;
    strokeWidth?: number;
    class?: string;
    "aria-hidden"?: "true";
  }>
> = {
  swords: Swords,
  skull: Skull,
  handshake: Handshake,
  flame: Flame,
  crown: Crown,
  eye: Eye,
  bug: Bug,
  castle: Castle,
  gem: Gem,
  star: Star,
  zap: Zap,
  droplet: Droplet,
  "circle-dot": CircleDot,
  pin: Pin,
  pencil: Pencil,
  x: X,
  check: Check,
  "circle-question-mark": CircleQuestionMark,
  lightbulb: Lightbulb,
};

const Icon = $derived(ICONS[name]);
</script>

<Icon {size} strokeWidth={1.5} aria-hidden="true" class="shrink-0 {extra}" />
