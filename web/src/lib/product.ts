import { READ_TRACKERS_WORDS } from './formats.ts';

export const PRODUCT = {
  name: 'LightTracker',
  /** Synced with Cargo.toml workspace version by scripts/version.ts. */
  version: '0.1.0',
  /** Verified against Cargo.toml, package.json, metainfo, man page, and packaging by test/repository.test.ts. */
  repository: 'https://github.com/Lehonti/LightTracker',
  description: `A tracker-module player: ${READ_TRACKERS_WORDS} songs play in your browser, their patterns running as light. Nothing leaves your device.`,
  shortDescription: 'Plays tracker modules in your browser.',
  welcome: 'Drop tracker modules here, a file or a whole folder. They play right here, and stay on your device.',
} as const;

/** Page background colors mirrored to manifest and theme-color meta tags. */
export const GROUND = {
  dark: '#04070a',
  light: '#d9dfcc',
} as const;
