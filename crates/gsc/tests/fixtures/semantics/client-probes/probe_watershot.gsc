//	What a water brush stops (docs/research/cod11-combat.md 2.4, "Water"),
//	1.1, 1.5 and United Offensive. The brush is 72 deep: mp_harbor's south
//	basin (top -120), UO's mp_arnhem (top -48). Without a client:
//
//	PROBE trace <time> <name> <chars> <fraction> <position> <surfacetype>
//		bulletTrace, `chars` its hitCharacters
//	PROBE item <time> <origin 3 s later>	a weapon spawned 40 above
//
//	With an axis (`--probe-weapon kar98k_mp --probe-uo-weapon direct`) and an
//	allied client (`--save-demo`, whose capture holds the impact events),
//	tied to script_origins: per phase the shooter's feet, the victim's and
//	what the shooter looks at, then three rounds, or three swings:
//
//	PROBE phase <time> <name> <shooter> <victim> <aim>
//	PROBE hit <time> <mod> <damage> <hitloc> <point>
//
//	The callback takes no health.
//
//	Run: PROBE_SECS=140 PROBE_UNTIL='PROBE done', mp_harbor (mp_arnhem on UO)
//	+set probe_part round. 9 s later the axis client, --probe-secs 170; 2 s
//	after it the allied one, --probe-secs 86.

main()
{
	precacheItem("kar98k_mp");
	thread run();
	maps\mp\gametypes\tdm::main();
	level.callbackPlayerDamage = ::log_damage;
}

log_damage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc)
{
	//	mp_harbor's basin kills whoever is in it.
	if (sMeansOfDeath == "MOD_TRIGGER_HURT")
		return;
	logPrint("PROBE hit " + gettime() + " " + sMeansOfDeath + " " + iDamage + " " + sHitLoc + " " + vPoint + "\n");
}

trace(name, a, b)
{
	for (chars = 0; chars < 2; chars++)
	{
		t = bullettrace(level.w + a, level.w + b, chars, undefined);
		logPrint("PROBE trace " + gettime() + " " + name + " " + chars + " " + t["fraction"] + " " + t["position"] + " " + t["surfacetype"] + "\n");
	}
}

run()
{
	wait 1;
	//	The surface over the site, its bed 72 below.
	level.w = (-7000, -5500, -120);
	if (getcvar("mapname") == "mp_arnhem")
		level.w = (4000, -3000, -48);
	trace("down", (0, 0, 60), (0, 0, -40));
	trace("down_to_bed", (0, 0, 60), (0, 0, -200));
	trace("slant", (0, 0, 60), (100, 0, -40));
	trace("inside", (0, 0, -20), (60, 0, -40));
	trace("inside_to_bed", (0, 0, -20), (0, 0, -200));
	trace("up", (0, 0, -40), (0, 0, 60));
	trace("up_slant", (0, 0, -40), (100, 0, 60));
	trace("on_surface", (0, 0, 0), (0, 0, -40));
	trace("above", (0, 0, 40), (100, 0, 10));
	item = spawn("mpweapon_kar98k", level.w + (0, 0, 40));
	wait 3;
	at = "gone";
	if (isdefined(item))
		at = item.origin;
	logPrint("PROBE item " + gettime() + " " + at + "\n");
	if (getcvar("probe_part") == "")
	{
		logPrint("PROBE done\n");
		return;
	}
	while (!isdefined(player("axis")) || !isdefined(player("allies")))
		wait 0.05;
	wait 1;
	level.s = spawn("script_origin", (0, 0, 0));
	level.v = spawn("script_origin", (0, 0, 0));
	player("axis") thread tie(level.s);
	player("allies") thread tie(level.v);
	in(0);
	//	The victim's knees 20 under the surface, his chest 10 over it.
	shoot("over_to_knee", (100, 0, -10), (0, 0, -40), (0, 0, -20));
	shoot("over_to_chest", (100, 0, -10), (0, 0, -40), (0, 0, 10));
	shoot("steep_to_knee", (200, 0, 40), (0, 0, -40), (0, 0, -20));
	shoot("under_to_knee", (100, 0, -70), (0, 0, -40), (0, 0, -20));
	shoot("under_to_chest", (100, 0, -70), (0, 0, -40), (0, 0, 10));
	shoot("over_to_sunk", (100, 0, -10), (0, 0, -70), (0, 0, -30));
	swing("melee_over_to_knee", (36, 0, -20), (0, 0, -40), (0, 0, -20));
	swing("melee_over_to_chest", (36, 0, -20), (0, 0, -40), (0, 0, 10));
	swing("melee_under_to_knee", (36, 0, -70), (0, 0, -40), (0, 0, -20));
	swing("melee_water", (300, 0, -20), (0, 0, -40), (290, 0, -20));
	blast("blast_over", (60, 0, 20));
	blast("blast_under", (60, 0, -20));
	place((60, 0, 0), (0, 0, -70), (0, 0, 0));
	blast("blast_over_sunk", (60, 0, 20));
	//	The allied client leaves by itself, which writes its capture.
	wait 10;
	logPrint("PROBE done\n");
}

player(team)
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

tie(to)
{
	self setorigin(to.origin);
	self linkto(to);
	for (;;)
	{
		self.health = 100;
		if (isdefined(level.aim))
			self setplayerangles(level.aim);
		wait 0.05;
	}
}

place(s, v, aim)
{
	level.s.origin = level.w + s;
	level.v.origin = level.w + v;
	level.aim = vectortoangles(aim - s - (0, 0, 60));
	wait 1.5;
}

phase(name, s, v, aim)
{
	place(s, v, aim);
	logPrint("PROBE phase " + gettime() + " " + name + " " + player("axis").origin + " " + player("allies").origin + " " + (level.w + aim) + "\n");
}

in(buttons)
{
	player("axis") iprintln("PROBE_IN " + buttons + " 0 0");
}

press(buttons)
{
	for (i = 0; i < 3; i++)
	{
		in(buttons);
		wait 0.1;
		in(0);
		wait 2;
	}
}

shoot(name, s, v, aim)
{
	phase(name, s, v, aim);
	player("axis") setWeaponSlotClipAmmo("primary", 5);
	press(1);
}

swing(name, s, v, aim)
{
	phase(name, s, v, aim);
	press(32);
}

blast(name, at)
{
	logPrint("PROBE phase " + gettime() + " " + name + " " + (level.w + at) + " " + player("allies").origin + "\n");
	radiusDamage(level.w + at, 200, 20, 20);
	wait 1;
}
