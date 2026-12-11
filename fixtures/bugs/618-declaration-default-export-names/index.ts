import Title from "./Title.svelte"
import Badge from "./Badge.svelte"

export const componentMap = {
  title: Title,
  badge: Badge,
}

export const routes = [{ path: "/", component: Title }]
