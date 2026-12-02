import LinkList from '@x/ui/link-list';
import Relative from '../../ui/src/LinkList.svelte';
import { LinkList as Barrel } from '@x/ui';

LinkList(null, { keys: ['a'], href: (key) => key.toFixed() });
Relative(null, { keys: ['a'], href: (key) => key.toFixed() });
Barrel(null, { keys: ['a'], href: (key) => key.toFixed() });
