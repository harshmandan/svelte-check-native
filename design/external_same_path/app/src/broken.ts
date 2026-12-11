import { View as Alpha } from '../../alpha/src/ui';
import { View as Beta } from '../../beta/src/ui';
import Own from './View.svelte';

Alpha(null, { model: { beta: 1 } });
Beta(null, { model: { alpha: 'a' } });
Own(null, { model: true });
