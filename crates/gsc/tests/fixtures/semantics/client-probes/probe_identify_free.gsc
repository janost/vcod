//	Whom `ps.stats[3]` and `stats[4]` name to a free spectator (docs/protocol-1.1.md, "Whom
//	`stats[3]` names"). Stock tdm on mp_carentan, any patch.
//
//	One `--probe-team allies --probe-uo-weapon direct` client and a second client who
//	picks no team, 256 units in front of him and looking back at his chest.
//
//	PROBE phase <time> <name>

main()
{
	thread run();
	maps\mp\gametypes\tdm::main();
}

find(state)
{
	players = getentarray("player", "classname");
	for (i = 0; i < players.size; i++)
		if (isdefined(players[i].sessionstate) && players[i].sessionstate == state)
			return players[i];
	return undefined;
}

hold(spot, yaw)
{
	self setOrigin(spot);
	for (;;)
	{
		self setPlayerAngles((0, yaw, 0));
		wait 0.05;
	}
}

run()
{
	target = undefined;
	viewer = undefined;
	while (!isdefined(viewer) || !isdefined(target))
	{
		wait 0.05;
		target = find("playing");
		viewer = find("spectator");
	}
	wait 2;
	target thread hold((1256, 1216, -23), 180);
	viewer thread hold((1000, 1216, 10), 0);
	wait 1;
	logPrint("PROBE viewer " + viewer.sessionteam + " " + viewer.origin + " target " + target.sessionteam + " " + target.origin + "\n");
	logPrint("PROBE phase " + gettime() + " free\n");
	wait 1;
	target.health = 40;
	logPrint("PROBE phase " + gettime() + " hurt\n");
	wait 1;
	logPrint("PROBE done\n");
}
