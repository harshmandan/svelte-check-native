async function $$render() {
  const kinds = ["a", "b"] as const;
  interface CardProps { title: string; kind: (typeof kinds)[number] }
  let { title, kind }: CardProps = null as any;
  return { props: {} as CardProps, exports: {}, bindings: "" as "" };
}
const __svn_component_default = __svn_fn_component(null as any as { props: Awaited<ReturnType<typeof $$render>>['props']; exports: Awaited<ReturnType<typeof $$render>>['exports']; bindings: Awaited<ReturnType<typeof $$render>>['bindings'] });
type __svn_component_default = ReturnType<typeof __svn_component_default>;
export default __svn_component_default;
