// What the overlay generates for the app's own src/View.svelte, at the
// same path relative to the app as each package's View.svelte.
declare const View: (internal: unknown, props: { own: boolean }) => void;
export default View;
