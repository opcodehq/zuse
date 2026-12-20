// Copied from apps/web-solid/src/features/interns by scripts/sync-mascots.mjs. Do not edit.
// Written by crates/protocol/src/presentation/intern_mascots/tests.rs. Do not edit.
import type { Mascot } from "./mascot-motion";

/** New Interns start with one of the first this many mascots and colours. */
export const DEFAULT_MASCOTS = 9;
export const DEFAULT_COLORS = 8;
export const mascots: Mascot[] = [
  { id: "bolt", name: "Pebble", about: "Wide awake and ready to start", body: "squircle", look: "neutral" },
  { id: "ace", name: "Comet", about: "Thrilled about everything", body: "ball", look: "excited" },
  { id: "brawler", name: "Brick", about: "Heavy lids and nothing to prove", body: "pill", look: "unimpressed" },
  { id: "hex", name: "Hex", about: "Knows it did a good job", body: "hexagon", look: "proud" },
  { id: "squire", name: "Bean", about: "Eyebrows up, always asking", body: "egg", look: "curious" },
  { id: "shade", name: "Slab", about: "Tall, with no comment", body: "tall", look: "unimpressed" },
  { id: "rogue", name: "Wink", about: "In on the joke", body: "squircle", look: "wink" },
  { id: "viking", name: "Doze", about: "Half asleep, floating along", body: "cloud", look: "sleepy" },
  { id: "bones", name: "Rosy", about: "Round and happy", body: "ball", look: "happy" },
  { id: "cheeky", name: "Cheeky", about: "Tongue out, up to something", body: "pebble", look: "cheeky" },
  { id: "giggles", name: "Giggles", about: "Laughs at its own jokes", body: "squircle", look: "laughing" },
  { id: "nova", name: "Nova", about: "Stars in both eyes", body: "gem", look: "excited" },
  { id: "puzzle", name: "Puzzle", about: "Still working it out", body: "squircle", look: "confused" },
  { id: "blush", name: "Blush", about: "Peeks, then looks away", body: "egg", look: "shy" },
  { id: "gasp", name: "Gasp", about: "Did not see that coming", body: "tall", look: "surprised" },
  { id: "schemer", name: "Schemer", about: "Has a plan and won't say", body: "triangle", look: "suspicious" },
  { id: "champ", name: "Champ", about: "Chin up, chest out", body: "squircle", look: "proud" },
  { id: "sleuth", name: "Sleuth", about: "Checks everything twice", body: "hexagon", look: "suspicious" },
  { id: "goggles", name: "Goggles", about: "Enormous eyes, misses nothing", body: "ball", look: "wide" },
  { id: "dizzy", name: "Dizzy", about: "One eye each way", body: "pebble", look: "dizzy" },
  { id: "dew", name: "Dewdrop", about: "Sad, but still showing up", body: "drop", look: "sad" },
  { id: "jitter", name: "Jitter", about: "Had too much coffee", body: "cloud", look: "scared" },
  { id: "ember", name: "Ember", about: "Gritted teeth and full focus", body: "triangle", look: "angry" },
  { id: "napper", name: "Napper", about: "Five more minutes", body: "pill", look: "sleepy" },
  { id: "facet", name: "Facet", about: "Sees every side", body: "gem", look: "curious" },
  { id: "breeze", name: "Breeze", about: "Nothing but blue skies", body: "cloud", look: "happy" },
];
export const colors = [
  { id: "coral", body: 0xfb2f2f },
  { id: "yellow", body: 0xffc400 },
  { id: "green", body: 0x00c853 },
  { id: "lime", body: 0xc9ec10 },
  { id: "violet", body: 0x743fe5 },
  { id: "teal", body: 0x00c9bd },
  { id: "blue", body: 0x108dfb },
  { id: "pink", body: 0xfa167f },
  { id: "orange", body: 0xff6a00 },
];
