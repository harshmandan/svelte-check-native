import { View as Alpha } from '../../alpha/src/ui';
import { View as Beta } from '../../beta/src/ui';
import Own from './View.svelte';

Alpha(null, { model: { alpha: 'a' } });
Beta(null, { model: { beta: 1 } });
Own(null, { own: true });
