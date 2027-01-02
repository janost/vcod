// A CoD2 gametype for tools/run_probe_cod2_gsc.sh with no client: a test client
// stands in the open on mp_toujane and dies by `suicide`. Each row traces from a
// to b about him or his corpse: `bulletTrace`'s fraction, whom it met, surface
// and normal, `bulletTracePassed`, `sightTracePassed`, with `hitCharacters` 0,
// then 1. Last `bulletTrace` passing `who`. `dying` and `cloned` run in the
// killed callback, where the dying man himself still stops `hitCharacters` 1
// (`other` in `cloned`'s). `end` starts a frame ahead of `deathAnimDuration`.
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

startGameType()
{
	precacheItem("kar98k_mp");
	precacheModel("xmodel/playerbody_german_africa01");
	game["state"] = "playing";
	thread join();
}

join()
{
	// Sooner it is a "reconnect rejected : too soon".
	wait 5;
	addTestClient();
}

nothing(a, b, c, d, e, f, g, h, i, j)
{
}

playerConnect()
{
	self waittill("begin");
	self.sessionteam = "none";
	self.spectatorclient = -1;
	self.archivetime = 0;
	self.psoffsettime = 0;
	self.statusicon = "";
	self.maxhealth = 100;
	self.sessionstate = "playing";
	self.health = 100;
	self spawn((-440, 1840, 146.125), (0, 0, 0));
	self giveWeapon("kar98k_mp");
	self setSpawnWeapon("kar98k_mp");
	self setModel("xmodel/playerbody_german_africa01");
	wait 1;
	self probe();
}

probe()
{
	level.callbackPlayerKilled = ::playerKilled;
	rows("living", self, 1);
	self suicide();
	rows("after", level.corpse, 1);
	wait 0.05;
	rows("frame", level.corpse, 1);
	while(getTime() < level.ends - 50)
		wait 0.05;
	for(i = 0; i < 4; i++)
	{
		rows("end" + i, level.corpse, 1);
		wait 0.05;
	}
	wait 2;
	rows("late", level.corpse, 1);
	logPrint("PROBE corpse done\n");
}

playerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc, timeOffset, deathAnimDuration)
{
	self.sessionstate = "dead";
	rows("dying", self, 1);
	level.ends = getTime() + deathAnimDuration;
	level.corpse = self clonePlayer(deathAnimDuration);
	rows("cloned", level.corpse, 1);
}

rows(when, who, chars)
{
	at = who.origin;
	row(when + " down", who, chars, at + (0, 0, 100), at - (0, 0, 20));
	row(when + " down_14", who, chars, at + (14, 0, 100), at + (14, 0, -20));
	row(when + " down_16", who, chars, at + (16, 0, 100), at + (16, 0, -20));
	row(when + " corner", who, chars, at + (13, 13, 100), at + (13, 13, -20));
	row(when + " side_5", who, chars, at + (-60, 0, 5), at + (60, 0, 5));
	row(when + " side_35", who, chars, at + (-60, 0, 35), at + (60, 0, 35));
	row(when + " side_65", who, chars, at + (-60, 0, 65), at + (60, 0, 65));
	row(when + " side_75", who, chars, at + (-60, 0, 75), at + (60, 0, 75));
}

row(name, who, chars, a, b)
{
	line = "PROBE " + name;
	for(i = 0; i <= chars; i++)
	{
		r = bulletTrace(a, b, i, undefined);
		met = "none";
		if(isDefined(r["entity"]))
		{
			met = "other";
			if(r["entity"] == who)
				met = "him";
		}
		line += " | " + r["fraction"] + " " + met + " " + r["surfacetype"] + " " + r["normal"];
		line += " " + bulletTracePassed(a, b, i, undefined) + " " + sightTracePassed(a, b, i, undefined);
	}
	r = bulletTrace(a, b, chars, who);
	logPrint(line + " | " + r["fraction"] + "\n");
}
