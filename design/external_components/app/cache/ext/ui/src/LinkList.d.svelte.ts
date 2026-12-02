// What the overlay generates for ui/src/LinkList.svelte. `./fmt` is the
// real ui/src/fmt.ts, reached from this mirror through `rootDirs`.
import { fmt } from './fmt';
declare const LinkList: (
	internal: unknown,
	props: { keys: string[]; href: (key: string) => ReturnType<typeof fmt> },
) => void;
export default LinkList;
