import LinkList from '@x/ui/link-list';
import Relative from '../../ui/src/LinkList.svelte';
import { LinkList as Barrel } from '@x/ui';

LinkList(null, { keys: ['a'], href: (key) => key.toUpperCase() });
Relative(null, { keys: ['a'], href: (key) => key.toUpperCase() });
Barrel(null, { keys: ['a'], href: (key) => key.toUpperCase() });
