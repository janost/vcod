//	How a corpse flies and lands (docs/research/cod11-combat.md 5.3). dm. The
//	first player to play is put in the air or knocked off his feet, cloned
//	alive on the same frame, and the clone logged every frame:
//
//	PROBE case <name> <time> <origin>
//	PROBE body <name> <time> <origin> <angles * 100>
//	PROBE gone <name> <time>
//
//	`fall` and `long` drop from 200 and 500 over the street, `wall` flies into
//	the first wall near a spawn, `edge0` to `edge3` over the first drops near
//	one, `solid` starts under the street. On mp_itemtest (probe_nodrop's
//	header) only `nodrop`, in the no-drop box, and `beside`. The client's
//	snapshots carry the clones' trajectories. Run: SECS=60, one --net-probe client with
//	--probe-team allies --probe-yaw 30 --save-snapshots.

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

dir_of(n)
{
	return anglestoforward((0, n * 45, 0));
}

ground(at)
{
	t = bullettrace(at + (0, 0, 40), at + (0, 0, -400), false, undefined);
	if (t["fraction"] == 0 || t["fraction"] == 1)
		return undefined;
	return t["position"];
}

find_wall()
{
	spawns = getentarray("mp_deathmatch_spawn", "classname");
	for (i = 0; i < spawns.size; i++)
	{
		for (n = 0; n < 8; n++)
		{
			dir = dir_of(n);
			at = spawns[i].origin + (0, 0, 60);
			t = bullettrace(at, at + maps\mp\_utility::vectorScale(dir, 300), false, undefined);
			if (t["fraction"] < 0.9 && t["fraction"] > 0.4 && t["normal"][2] == 0)
			{
				self.probe_dir = dir;
				return t["position"] - maps\mp\_utility::vectorScale(dir, 50);
			}
		}
		wait 0.05;
	}
	return undefined;
}

find_edge(skip)
{
	spawns = getentarray("mp_deathmatch_spawn", "classname");
	for (i = 0; i < spawns.size; i++)
	{
		for (n = 0; n < 8; n++)
		{
			dir = dir_of(n);
			last = ground(spawns[i].origin);
			for (d = 32; d <= 224 && isdefined(last); d = d + 32)
			{
				next = ground(spawns[i].origin + maps\mp\_utility::vectorScale(dir, d));
				if (isdefined(next) && last[2] - next[2] > 60)
				{
					if (skip > 0)
					{
						skip = skip - 1;
						last = undefined;
						continue;
					}
					self.probe_dir = dir;
					return last - maps\mp\_utility::vectorScale(dir, 16) + (0, 0, 1);
				}
				last = next;
			}
		}
		wait 0.05;
	}
	return undefined;
}

knock(dir)
{
	self.health = 1000;
	self finishPlayerDamage(self, self, 200, 0, "MOD_RIFLE_BULLET", self getCurrentWeapon(), self.origin, dir, "torso_upper");
	self.health = 1000;
}

fly(name, at, dir, delay)
{
	if (!isdefined(at))
	{
		logPrint("PROBE none " + name + "\n");
		return;
	}
	self setorigin(at);
	wait delay;
	if (isdefined(dir))
		self knock(dir);
	logPrint("PROBE case " + name + " " + getTime() + " " + self.origin + "\n");
	body = self cloneplayer();
	for (k = 0; k < 28; k++)
	{
		if (!isdefined(body))
		{
			logPrint("PROBE gone " + name + " " + getTime() + "\n");
			return;
		}
		a = body.angles;
		logPrint("PROBE body " + name + " " + getTime() + " " + body.origin + " " + (a[0] * 100, a[1] * 100, a[2] * 100) + "\n");
		wait 0.05;
	}
}

run()
{
	self endon("disconnect");
	if (getcvar("mapname") == "mp_itemtest")
	{
		self fly("nodrop", (520, 1873, -120), undefined, 0.1);
		self fly("beside", (520, 1840, -120), undefined, 0.1);
	}
	else
	{
		street = (900, 1930, -40);
		self fly("fall", street + (0, 0, 200), undefined, 0.1);
		self fly("long", street + (0, 0, 500), undefined, 0.1);
		wall = self find_wall();
		self fly("wall", wall, self.probe_dir, 0.05);
		for (n = 0; n < 4; n++)
		{
			edge = self find_edge(n * 3);
			dir = self.probe_dir;
			self fly("edge" + n, edge, (dir[0] * 0.8, dir[1] * 0.8, 0.6), 0.3);
		}
		self fly("solid", street + (0, 0, -120), undefined, 0.05);
	}
	logPrint("PROBE done " + getTime() + "\n");
}
