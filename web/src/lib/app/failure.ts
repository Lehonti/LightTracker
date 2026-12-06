import type { ModuleError } from '../module.ts';

export type AudioError =
  | { readonly kind: 'noWebAudio' }
  | { readonly kind: 'noWorklet' }
  | { readonly kind: 'workletFailed'; readonly reason: string };

export type FileFailure =
  | { readonly kind: 'unreadable' }
  | { readonly kind: 'notKept' }
  | { readonly kind: 'engineUnavailable' }
  | { readonly kind: 'format'; readonly error: ModuleError };

export type Failure = FileFailure | { readonly kind: 'silent'; readonly error: AudioError };
