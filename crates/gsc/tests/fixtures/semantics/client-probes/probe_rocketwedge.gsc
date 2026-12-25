//	Whether a body comes to rest in the air at mp_rocket's crease (9499.24,
//	1955.04, 280.29). probe_wedge's shape: under probe_teleport 1 it respawns
//	every allied player at each trial spot, at rest, 3 s apart, and logs the
//	origin every frame for 2 s. Run: PROBE_SECS=40 PROBE_UNTIL='PROBE done',
//	mp_rocket +set probe_teleport 1. 9 s later --probe-team allies
//	--probe-fall [--probe-fall-walk <yaw>] --probe-secs 30.
//	cod11-player-clip.md 14 reads the runs.

main()
{
	thread watch();
	maps\mp\gametypes\dm::main();
}

watch()
{
	if (getcvar("probe_teleport") != "1")
		return;
	if (getcvar("mapname") != "mp_rocket")
	{
		logPrint("PROBE teleport unsupported " + getcvar("mapname") + "\n");
		return;
	}
	wait 1;
	for (;;)
	{
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
			players[i] try_trials();
		wait 0.05;
	}
}

try_trials()
{
	if (!isdefined(self.sessionstate))
		return;
	if (self.sessionstate != "playing")
		return;
	if (isdefined(self.probe_running))
		return;
	if (self.pers["team"] != "allies")
		return;
	self.probe_running = 1;
	self thread trials();
}

trials()
{
	// The bot's rest, a drop onto it from above, and the node 13.5 north
	// it pressed at.
	spots[0] = (9499.24, 1955.04, 280.29);
	spots[1] = (9499.24, 1955.04, 297);
	spots[2] = (9499.3, 1968.6, 284.1);
	wait 3;
	for (i = 0; i < spots.size; i++)
	{
		self.maxhealth = 1000;
		self.health = 1000;
		// `spawn`, not `setOrigin`: a respawn starts the body at rest,
		// where a teleport keeps the walk's velocity.
		self spawn(spots[i], (0, 0, 0));
		logPrint("PROBE drop " + getTime() + " " + i + " " + spots[i] + "\n");
		for (f = 0; f < 40; f++)
		{
			wait 0.05;
			logPrint("PROBE f " + getTime() + " " + i + " " + self.origin + "\n");
		}
		wait 0.5;
	}
	logPrint("PROBE done " + getTime() + "\n");
}
