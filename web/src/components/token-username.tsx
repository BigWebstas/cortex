import { Input } from "@/components/ui/aurora/input"

/**
 * Password managers file a saved password under a username. This hidden field
 * gives the API token a stable one.
 */
export function TokenUsername() {
  return (
    <div hidden>
      <Input
        aria-label="Username"
        name="username"
        autoComplete="username"
        value="cortex-api-token"
        readOnly
      />
    </div>
  )
}
