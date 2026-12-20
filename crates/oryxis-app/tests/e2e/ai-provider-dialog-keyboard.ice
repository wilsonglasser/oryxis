viewport: 1200x750
mode: Zen
-----
# Settings > AI & MCP: "Set a provider" is on the keyboard ring like
# every other dialog, with NO default row (a bare Enter must not switch
# the provider). Tab walks the providers in list order; the list is its
# own scrollable and the window too short for all of it, so the ring
# reaching a row below the fold scrolls the list to it. The proof is a
# click on that row: the emulator refuses a target the list has scrolled
# off. Shift+Tab from nothing lands on Done (the walk wraps), Enter on it
# closes; Esc closes too. Last, a provider picked with the mouse then an
# Enter: the hover under the cursor is no ring, so the Enter must not
# fall back to the first row and put Anthropic back.
settle 250
click "Skip"
settle 250
click "Continue without password"
settle 250
# Settings > Features & Plugins: the AI Assistant toggle, by position
# (the `expect` is the loud failure if a row lands above it).
click (19, 20)
settle
click "Settings"
settle
click "Features & Plugins"
settle
expect "AI Assistant"
click (1142, 124)
settle
click "AI & MCP"
settle
click "Set a provider…"
settle
expect "Set a provider"
expect "Pick the service that answers the assistant, then its model and API key. The change applies right away."
# Nothing ringed: Enter is inert, the dialog stays and Anthropic too.
type enter
settle 250
expect "Pick the service that answers the assistant, then its model and API key. The change applies right away."
absent "Any OpenAI-compatible API, local or self-hosted: Ollama, LM Studio, llama.cpp, vLLM…"
# Thirteen providers, Custom last: the first Tab rings Anthropic, the
# thirteenth Custom.
type tab
type tab
type tab
type tab
type tab
type tab
type tab
type tab
type tab
type tab
type tab
type tab
type tab
settle 250
screenshot ai-provider-ring-scrolled
click "Custom"
settle 250
expect "Any OpenAI-compatible API, local or self-hosted: Ollama, LM Studio, llama.cpp, vLLM…"
type escape
settle 250
absent "Pick the service that answers the assistant, then its model and API key. The change applies right away."
# The page's card follows the pick.
expect "Custom"
click "Set a provider…"
settle
expect "Pick the service that answers the assistant, then its model and API key. The change applies right away."
type shift+tab
settle 250
type enter
settle 250
absent "Pick the service that answers the assistant, then its model and API key. The change applies right away."
click "Set a provider…"
settle
click "OpenAI"
settle 250
type enter
settle 250
type escape
settle 250
absent "Pick the service that answers the assistant, then its model and API key. The change applies right away."
expect "OpenAI"
absent "Anthropic"
