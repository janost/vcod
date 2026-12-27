//	How a corpse comes to rest on a slope (docs/research/cod11-combat.md 5.3).
//	dm. The script looks round the dm spawns for eight pieces of sloped
//	ground, then drops the first player to play on each in turn from 24 up,
//	lets him settle for 0.6 s, clones him alive and logs the clone every frame
//	for 0.4 s:
//
//	PROBE slope <n> <time> <origin> <yaw> <ground normal>
//	PROBE body <n> <time> <origin> <angles * 100>
//
//	`slope` is the player's own origin as he is cloned, the normal a
//	`bulletTrace` straight down his middle. Run: SECS=45, mp_carentan (UO:
//	mp_foy), one --net-probe client with --probe-team allies --probe-yaw 30.

main()
{
	thread watch_players();
	maps\mp\gametypes\dm::main();
}

watch_players()
{
	wait 1;
	for (;;)
	{
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
		{
			p = players[i];
			if (!isdefined(level.probe_done) && isdefined(p.sessionstate) && p.sessionstate == "playing")
			{
				level.probe_done = 1;
				p thread run();
			}
		}
		wait 0.05;
	}
}

find_slopes()
{
	spots = [];
	spawns = getentarray("mp_deathmatch_spawn", "classname");
	for (i = 0; i < spawns.size && spots.size < 8; i++)
	{
		found = 0;
		for (x = -192; x <= 192 && !found; x = x + 48)
		{
			for (y = -192; y <= 192 && !found; y = y + 48)
			{
				at = spawns[i].origin + (x, y, 40);
				t = bullettrace(at, at + (0, 0, -160), false, undefined);
				if (t["fraction"] < 1 && t["fraction"] > 0 && t["normal"][2] > 0.75 && t["normal"][2] < 0.96)
				{
					spots[spots.size] = t["position"];
					found = 1;
				}
			}
		}
		wait 0.05;
	}
	return spots;
}

run()
{
	self endon("disconnect");
	spots = find_slopes();
	for (n = 0; n < spots.size; n++)
	{
		self setorigin(spots[n] + (0, 0, 24));
		wait 0.6;
		t = bullettrace(self.origin + (0, 0, 30), self.origin + (0, 0, -60), false, self);
		logPrint("PROBE slope " + n + " " + getTime() + " " + self.origin + " " + self.angles[1] + " " + t["normal"] + "\n");
		body = self cloneplayer();
		for (k = 0; k < 8; k++)
		{
			a = body.angles;
			logPrint("PROBE body " + n + " " + getTime() + " " + body.origin + " " + (a[0] * 100, a[1] * 100, a[2] * 100) + "\n");
			wait 0.05;
		}
	}
	logPrint("PROBE done " + getTime() + "\n");
}
