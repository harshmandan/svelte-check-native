<script lang="ts">
    function one(_node: Element) {}
    function two(_node: Element, _p: number) {}
    let active = true;
</script>

<div use:one={active ? 'pointer' : 'auto'}></div>
<svelte:body use:one={active ? 'pointer' : 'auto'} />
<div use:one={  3  }></div>
<div use:two={'x'}></div>
<div use:two={  active  }></div>
<div   use:one  =  {  2  }></div>
<div use:one  =  {4}></div>
