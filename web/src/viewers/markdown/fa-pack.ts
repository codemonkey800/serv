// Font Awesome Free 6.7.2 solid icons for `fa:` icons in diagrams, with the old names added as
// aliases. Import it dynamically only, so it stays in a chunk of its own.
import pack from '@iconify-json/fa6-solid/icons.json';
import type { IconifyJSON } from 'mermaid';
import { FA_ALIASES } from './fa-aliases';

const oldNames = Object.entries(FA_ALIASES).map(([old, name]) => [old, { parent: name }]);
const aliases: NonNullable<IconifyJSON['aliases']> = { ...pack.aliases, ...Object.fromEntries(oldNames) };
// Outside a label, `fa:fa-user` asks the pack for `fa-user`.
const prefixed = [...Object.keys(pack.icons), ...Object.keys(aliases)].map((name) => [`fa-${name}`, { parent: name }]);
const faPack: IconifyJSON = { ...pack, aliases: { ...aliases, ...Object.fromEntries(prefixed) } };

export default faPack;
