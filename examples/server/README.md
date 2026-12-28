# Running a vcod server

| File | For |
|---|---|
| `cod1.cfg` | Call of Duty 1.1 and 1.5 |
| `uo.cfg` | United Offensive 1.51 |
| `cod2.cfg` | Call of Duty 2 1.3 |
| `cod4.cfg` | Call of Duty 4 1.7 |
| `vcod@.service` | One systemd unit for all four |

Each config starts a server for 16 with bots up to 6 players and six stock
maps. It is on your network only: `set dedicated 2` puts it on the public
list. rcon stays off until you give it a password.

## By hand

Copy the config of your game, change it, and start:

```
vcod-server --game-dir "/path/to/Call of Duty 2" --config cod2.cfg
```

United Offensive needs `--game uo` too. In PowerShell write `.\vcod-server`.

## As a service on Linux

For CoD2; the other games are `cod1`, `uo` and `cod4` in place of `cod2`.

1. Put `vcod-server` into `/opt/vcod/` and the game's install into
   `/opt/games/cod2/` (for `uo` the folder that holds `main/` and `uo/`).
2. Make a user for it, and give it the config, which may hold passwords:

   ```
   sudo useradd --system --user-group vcod
   sudo install -D -m 640 -g vcod cod2.cfg /etc/vcod/cod2.cfg
   ```

3. Install the unit and start it:

   ```
   sudo cp vcod@.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now vcod@cod2
   ```

`journalctl -u vcod@cod2` shows its log. The game log, the bans and the bots'
navigation graphs are in `/var/lib/vcod/cod2/`. After a change to the config:
`sudo systemctl restart vcod@cod2`. For two games on one machine give each its
own `net_port`.

All flags and settings:
[usage.md](https://github.com/janost/vcod/blob/master/docs/usage.md#server).
