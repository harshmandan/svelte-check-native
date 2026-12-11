async function $$render() {
  interface FormValues { name: string }
  let appMeta: FormValues = { name: "" };
  return { props: { appMeta } as { appMeta?: FormValues }, events: {}, slots: {}, bindings: "", exports: {} };
}
const __svn_component_default = __svn_infer(null as any as __SvnIsomorphicComponent<Awaited<ReturnType<typeof $$render>>["props"], Awaited<ReturnType<typeof $$render>>["events"], Awaited<ReturnType<typeof $$render>>["slots"], Awaited<ReturnType<typeof $$render>>["exports"], Awaited<ReturnType<typeof $$render>>["bindings"]> & { readonly __svn_events: Awaited<ReturnType<typeof $$render>>['events'] });
type __svn_component_default = InstanceType<typeof __svn_component_default>;
export default __svn_component_default;
