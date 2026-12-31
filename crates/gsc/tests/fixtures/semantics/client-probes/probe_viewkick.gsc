//	What `viewKick` leaves of a player's damage feedback (docs/research/coduo-diff.md 20.1).
//	Stock tdm on mp_carentan, UO only.
//
//	One `--probe-team allies --probe-uo-weapon direct` client, held still. Each phase
//	starts at 100 health: the call alone, the same with `maxhealth` written, a hit
//	alone, the call after a hit of the same frame and ahead of one.
//
//	PROBE phase <time> <name>

main()
{
	thread run();
	maps\mp\gametypes\tdm::main();
}

run()
{
	player = undefined;
	while (!isdefined(player))
	{
		wait 0.05;
		players = getentarray("player", "classname");
		if (players.size > 0 && isdefined(players[0].sessionstate) && players[0].sessionstate == "playing")
			player = players[0];
	}
	wait 2;
	from = player.origin + (100, 0, 40);
	player phase("kick");
	player viewKick(80, from);
	wait 1;
	player phase("maxhealth");
	player.maxhealth = 100;
	player viewKick(80, from);
	wait 1;
	player phase("hit");
	player doDamage(20, from);
	wait 1;
	player phase("hit_kick");
	player doDamage(20, from);
	player viewKick(80, from);
	wait 1;
	player phase("kick_hit");
	player viewKick(80, from);
	player doDamage(20, from);
	wait 1;
	logPrint("PROBE health " + player.health + "\n");
	logPrint("PROBE done\n");
}

phase(name)
{
	self.health = 100;
	logPrint("PROBE phase " + gettime() + " " + name + "\n");
}
