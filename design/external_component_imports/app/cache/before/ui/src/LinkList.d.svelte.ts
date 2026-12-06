// The overlay for ui/src/LinkList.svelte, specifiers as the component wrote them.
import { label } from 'dep';
import { shout } from '#lib/shout.js';
declare const LinkList: (
	internal: unknown,
	props: { keys: string[]; href: (text: ReturnType<typeof label>) => ReturnType<typeof shout> },
) => void;
export default LinkList;
