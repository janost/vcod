//	A rifle round that goes on through a player and comes back to its own
//	shooter (docs/research/cod11-combat.md 2.4, "A round and its own
//	shooter"). Stock tdm on mp_carentan, any patch.
//
//	Two `--probe-uo-weapon direct` clients: an axis target, then an allies
//	shooter (`--probe-weapon m1garand_mp`), crouched face to face along +x on
//	probe_passthru's brush floor. Each phase turns the shooter's view `pitch`
//	down and the target's `tpitch`, backs the shooter off for 0.6 s with the
//	target walking up against him, which bends both heads into the gap, and
//	taps one sighted round. The damage callback logs every hit and takes no
//	health:
//
//	PROBE phase <time> <name> pitch <degrees> tpitch <degrees>
//	PROBE round <time> <name> <victim> by <attacker> <iDamage> <iDFlags> <mod> <hitloc> <vPoint> health <health>
//
//	`victim` and `attacker` are `target` or `shooter`. Then each phase whose
//	round struck three times or more runs again as `<name>k`: the target has
//	1 health and the stock callback runs for him, so the first leg kills him.
//
//	Run: PROBE_SECS=150 PROBE_UNTIL='PROBE done', mp_carentan. 8 s later the
//	target, --probe-team axis --probe-uo-weapon direct --probe-secs 135; 3 s
//	after it the shooter, --probe-team allies --probe-weapon m1garand_mp
//	--probe-uo-weapon direct --probe-secs 132. The two walk into contact
//	because a setOrigin into each other leaves neither a body a trace can
//	meet (cod11-player-clip.md 6).

main()
{
	thread run();
	maps\mp\gametypes\tdm::main();
	level.probe_damage = level.callbackPlayerDamage;
	level.callbackPlayerDamage = ::probe_damage;
}

who(p)
{
	if (!isdefined(p) || !isPlayer(p) || !isdefined(p.pers["team"]))
		return "none";
	if (p.pers["team"] == "allies")
		return "shooter";
	return "target";
}

probe_damage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc)
{
	logPrint("PROBE round " + gettime() + " " + level.probe_phase + " " + who(self) + " by " + who(eAttacker) + " " + iDamage + " " + iDFlags + " " + sMeansOfDeath + " " + sHitLoc + " " + vPoint + " health " + self.health + "\n");
	level.probe_hits++;
	if (level.probe_kill && who(self) == "target")
		self [[level.probe_damage]](eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
}

team_player(team)
{
	players = getentarray("player", "classname");
	for (i = 0; i < players.size; i++)
	{
		p = players[i];
		if (isdefined(p.sessionstate) && p.sessionstate == "playing" && isdefined(p.pers["team"]) && p.pers["team"] == team)
			return p;
	}
	return undefined;
}

//	Crouched, with `buttons` and the forward key at `forward`.
send_in(player, buttons, forward)
{
	player iprintln("PROBE_IN " + buttons + " 128 -127 " + forward + " 0");
}

//	Both players back on their marks between the walks, and the rifle full.
hold()
{
	for (;;)
	{
		shooter = team_player("allies");
		target = team_player("axis");
		if (isdefined(shooter))
		{
			shooter setWeaponSlotClipAmmo("primary", 8);
			shooter giveMaxAmmo(shooter getcurrentweapon());
		}
		if (!level.probe_walk)
		{
			if (isdefined(shooter) && distance(shooter.origin, level.probe_a) > 0.5)
				shooter setorigin(level.probe_a);
			if (isdefined(target) && distance(target.origin, level.probe_b) > 0.5)
				target setorigin(level.probe_b);
		}
		wait 0.05;
	}
}

both_playing()
{
	while (!isdefined(team_player("allies")) || !isdefined(team_player("axis")))
		wait 0.05;
}

//	One phase; returns how many hits its round logged.
phase(name, pitch, tpitch, kill)
{
	both_playing();
	if (kill)
		wait 2;
	shooter = team_player("allies");
	target = team_player("axis");
	shooter setplayerangles((pitch, 0, 0));
	target setplayerangles((tpitch, 180, 0));
	send_in(target, 0, 0);
	send_in(shooter, 16, 0);
	wait 0.4;
	level.probe_walk = 1;
	send_in(target, 0, 127);
	send_in(shooter, 16, -127);
	wait 0.6;
	level.probe_phase = name;
	level.probe_hits = 0;
	level.probe_kill = kill;
	logPrint("PROBE phase " + gettime() + " " + name + " pitch " + pitch + " tpitch " + tpitch + "\n");
	if (kill)
		target.health = 1;
	send_in(shooter, 17, -127);
	wait 0.05;
	send_in(shooter, 16, -127);
	wait 0.15;
	level.probe_kill = 0;
	level.probe_walk = 0;
	return level.probe_hits;
}

run()
{
	level.probe_phase = "none";
	level.probe_hits = 0;
	level.probe_kill = 0;
	level.probe_walk = 0;
	level.probe_a = (1100, -376, -151.875);
	level.probe_b = level.probe_a + (34, 0, 0);
	setcvar("scr_forcerespawn", "1");
	wait 1;
	thread hold();
	both_playing();
	wait 3;
	again = [];
	n = 0;
	for (tpitch = 25; tpitch <= 85; tpitch += 20)
	{
		for (pitch = 0; pitch <= 50; pitch += 10)
		{
			if (phase("" + n, pitch, tpitch, 0) >= 3)
			{
				p = spawnstruct();
				p.name = n + "k";
				p.pitch = pitch;
				p.tpitch = tpitch;
				again[again.size] = p;
			}
			n++;
		}
	}
	for (i = 0; i < again.size; i++)
		phase(again[i].name, again[i].pitch, again[i].tpitch, 1);
	logPrint("PROBE done " + gettime() + "\n");
}
