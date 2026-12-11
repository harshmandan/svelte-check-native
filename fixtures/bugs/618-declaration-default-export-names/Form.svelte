<script lang="ts">
  interface FormValues {
    name: string
  }

  export let values: FormValues = { name: "" }
</script>

<input bind:value={values.name} />
