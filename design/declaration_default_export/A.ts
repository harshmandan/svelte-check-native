async function $$render() {
  interface FormValues { name: string }
  let appMeta: FormValues = { name: "" };
  return { props: { appMeta } as { appMeta?: FormValues }, events: {}, slots: {}, bindings: "", exports: {} };
}
interface $$IsomorphicComponent {
  new (options: import('svelte').ComponentConstructorOptions<Awaited<ReturnType<typeof $$render>>['props']>): import('svelte').SvelteComponent<Awaited<ReturnType<typeof $$render>>['props'], Awaited<ReturnType<typeof $$render>>['events'], Awaited<ReturnType<typeof $$render>>['slots']> & { $$bindings?: Awaited<ReturnType<typeof $$render>>['bindings'] } & Awaited<ReturnType<typeof $$render>>['exports'];
  z_$$bindings?: Awaited<ReturnType<typeof $$render>>['bindings'];
}
const __svn_component_default: $$IsomorphicComponent = null as any;
type __svn_component_default = InstanceType<typeof __svn_component_default>;
export default __svn_component_default;
