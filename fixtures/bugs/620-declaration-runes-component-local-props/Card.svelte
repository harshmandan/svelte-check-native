<script lang="ts">
  const kinds = ["a", "b"] as const

  interface CardProps {
    title: string
    kind: (typeof kinds)[number]
  }

  let { title, kind }: CardProps = $props()
</script>

<h2 class={kind}>{title}</h2>
