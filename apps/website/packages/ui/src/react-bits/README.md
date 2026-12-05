# React Bits Dither

Source: https://github.com/DavidHDev/react-bits/tree/main/src/content/Backgrounds/Dither
Demo: https://reactbits.dev/backgrounds/dither
Retrieved: 2026-09-16

`../shared-dither.ts` ports this background's wave and dither shaders to a
single WebGL pass, with the same defaults (wave speed 0.05, frequency 3,
amplitude 0.3, 4 colors, 2px pixels). One shared context renders every
instance on the page instead of three.js, React Three Fiber and a
postprocessing pass per instance. The accompanying license is copied from the
upstream repository.
