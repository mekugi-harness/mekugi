<script>
  import Button from "../src/lib/ui/Button.svelte";
  import * as Tooltip from "../src/lib/ui/tooltip/index.ts";
</script>

<Tooltip.Provider>
  <Button id="submit-check" type="submit" tooltip icon="send" label="Send check" />
  <Button id="reset-check" type="reset" tooltip label="Reset check">Reset</Button>
  <Button id="plain-check" tooltip icon="close" label="Close check" />
</Tooltip.Provider>
