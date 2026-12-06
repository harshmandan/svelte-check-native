// The overlay for ui/src/LinkList.svelte: `#lib/shout.js` resolved from the
// component's own package and written relative to it, reached through `rootDirs`;
// `dep` resolved through the `node_modules` link beside the mirrored package.
import { label } from 'dep';
import { shout } from './lib/shout.js';
declare const LinkList: (
	internal: unknown,
	props: { keys: string[]; href: (text: ReturnType<typeof label>) => ReturnType<typeof shout> },
) => void;
export default LinkList;
