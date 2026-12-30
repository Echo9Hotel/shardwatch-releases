#!/usr/bin/env bash
# Posts incoming/release.json on Discord. Used by both workflows.
set -e
if [ -z "$DISCORD_UPDATES" ]; then echo "DISCORD_UPDATES is not set, so nothing is posted."; exit 0; fi
jq '{
  allowed_mentions: { parse: [] },
  embeds: [{
    title: ("Shard Watch " + .version),
    url: "https://github.com/Echo9Hotel/shardwatch-releases/releases/latest",
    color: 15240260,
    description: (.notes | if length > 3500 then .[0:3500] + "\n\n..." else . end),
    fields: [
      { name: "Update", value: "Choose the orange Update button at the top of Shard Watch. If it is not there yet, open Settings, Updates, and choose Check for updates." },
      { name: "New here?", value: "[Download the setup file](https://github.com/Echo9Hotel/shardwatch-releases/releases/latest)" }
    ]
  }]
}' incoming/release.json > post.json
curl -sS --fail-with-body -o /dev/null -H "Content-Type: application/json" -d @post.json "$DISCORD_UPDATES" && echo "Posted."
