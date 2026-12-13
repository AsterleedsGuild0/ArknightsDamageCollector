// The native overlay consumes the same defaults and control ranges as the shared settings UI.
import { overlayDefaults, ranges } from '../gui/src/overlayConfig';
process.stdout.write(JSON.stringify({ defaults: overlayDefaults, ranges }));
