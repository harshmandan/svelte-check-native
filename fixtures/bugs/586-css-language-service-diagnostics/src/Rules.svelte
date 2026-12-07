<div class="a b c d" style="colr: red; -webkit-box-shadow: none">x</div>

<style>
  .a {}
  .b { -webkit-box-shadow: none; }
  @font-face { font-weight: bold; }
  .c { color: #abcde; }
  .d { color: rgb(1, 2); }
  .e { colr: red; }
  @foo bar;
  .f { display: inline; width: 10px; }
  .g { display: block; vertical-align: top; }
  .h { float: left; display: inline-block; }
  * { margin: 0px !important; }
  #id { color: red; color: blue; }
  .i { -moz-border-radius: 1px; border-radius: 1px; }
  .j { *zoom: 1; }
  .k { -webkit-foo: 1; }
  :global(.l) { vector-effect: none; }
  .m { padding: 1px; width: 2px; }
  @import url("x.css");
  .n { & .o { color: red; } }
  @container (min-width: 1px) { .p { color: red; } }
  @layer base { .q { color: red } }
</style>
