# Cenacle

Cenacle lets your coding agent ask other headless CLIs for help. The main
agent owns the conversation, verifies findings and recommends what to do.


## Get started

Install the binary from the repository root with `cargo install --locked --path .`.

For manual setup, run `cenacle init`. This writes the
[starter configuration](config.example.jsonc) to
`~/.config/cenacle/config.jsonc` and refuses to overwrite an existing file.
Review the commands and remove unwanted recipients before sending a brief.
