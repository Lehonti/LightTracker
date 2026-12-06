import type { AppState } from '../../lib/app/state.ts';
import { counted, failureWords, warningDetails, warningWords } from '../../lib/app/words.ts';
import { songOrders, songTitle, type ParseWarning } from '../../lib/module.ts';
import { PRODUCT } from '../../lib/product.ts';
import { unreachable } from '../../lib/result.ts';
import { hex2 } from '../../lib/view/text.ts';
import { text, type Dom } from './dom.ts';

let shownWarnings: readonly ParseWarning[] | undefined;
let lastOrder: { readonly load: number; readonly order: number } | undefined;

function markSongText(dom: Dom, warnings: readonly ParseWarning[]): void {
  dom.songTextButton.classList.toggle('noted', warnings.length > 0);
  dom.songTextButton.setAttribute('aria-label', warnings.length > 0 ? `Song text, ${counted(warnings.length, 'note')}` : 'Song text');
}

export function renderScreen(dom: Dom, state: AppState): void {
  const player = state.player;
  const entryId = player.kind === 'idle' ? undefined : player.kind === 'ready' ? player.song.entry : player.entry;
  const entry = entryId === undefined ? undefined : state.playlist.entries.find((item) => item.id === entryId);
  switch (player.kind) {
    case 'idle':
      text(dom.songTitle, PRODUCT.name);
      text(dom.songDetail, PRODUCT.shortDescription);
      break;
    case 'loading':
      text(dom.songTitle, entry?.name ?? '');
      text(dom.songDetail, 'Reading…');
      break;
    case 'failed':
      text(dom.songTitle, entry?.name ?? '');
      text(dom.songDetail, failureWords(player.failure));
      break;
    case 'ready': {
      const { module } = player.song;
      text(dom.songTitle, songTitle(module.title, entry?.name ?? ''));
      text(dom.songDetail, `${entry?.path ?? ''} · ${counted(module.channels, 'channel')}`);
      break;
    }
    default:
      unreachable(player);
  }

  // CSS drives playlist playing-bar animation from data-transport.
  const transport = player.kind === 'ready' ? player.song.transport : 'none';
  if (dom.app.dataset['transport'] !== transport) dom.app.dataset['transport'] = transport;

  const showing = player.kind === 'ready';
  dom.welcome.hidden = showing;
  dom.screen.style.visibility = showing ? 'visible' : 'hidden';
  if (!showing) {
    const empty = state.playlist.entries.length === 0;
    dom.welcomeDemo.hidden = !empty || state.audio !== undefined;
    text(dom.welcomeText,
      state.audio !== undefined
        ? failureWords({ kind: 'silent', error: state.audio })
        : player.kind === 'failed'
          ? player.failure.kind === 'engineUnavailable'
            ? failureWords(player.failure)
            : `${failureWords(player.failure)} Choose another song.`
          : empty
            ? PRODUCT.welcome
            : 'Choose a song in the playlist, or press Play.');
  }

  dom.telemetry.hidden = player.kind !== 'ready';
  if (player.kind !== 'ready') {
    dom.warning.hidden = true;
    if (shownWarnings !== undefined) markSongText(dom, []);
    shownWarnings = undefined;
    return;
  }
  const { view, warnings, load } = player.song;
  if (lastOrder?.load !== load) lastOrder = { load, order: songOrders(player.song.module, player.song.timeline, player.song.subsong).at(-1) ?? 0 };
  text(dom.telemetryOrder, `${hex2(view.order)}/${hex2(lastOrder.order)}`);
  text(dom.telemetryPattern, hex2(view.pattern));
  text(dom.telemetryRow, hex2(view.row));
  text(dom.telemetrySpeed, String(view.speed).padStart(2, '0'));
  // ST2 tempos can be fractional.
  text(dom.telemetryTempo, String(Math.round(view.tempo)).padStart(3, '0'));
  if (warnings === shownWarnings) return;
  shownWarnings = warnings;
  const note = warningWords(warnings);
  dom.warning.hidden = note === undefined;
  if (note !== undefined) {
    text(dom.warning, note);
    dom.warning.title = warningDetails(warnings).join('\n');
  }
  markSongText(dom, warnings);
}
