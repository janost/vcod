//	United Offensive: `clearVehiclePosition` on a dropped weapon and a corpse
//	in a vehicle's box (docs/research/coduo-vehicles.md 16). Stock tdm, no
//	client: past the reconnect limit the script adds a test client, stands
//	him over the lowest-numbered `script_vehicle`, has him drop an `mp40_mp`
//	there and clones him beside it, then the same 512 units off. A second on
//	it runs a `bulletTrace` down through the far corpse and one beside it,
//	and calls `clearVehiclePosition` on the vehicle. Then it spawns script
//	origins to read when the numbers are handed back.
//	UO's script `spawn` has no item classnames. Logged:
//
//	PROBE vehicle <number> <vehicletype> <origin>
//	PROBE item <tag> <number> <origin>
//	PROBE body <tag> <number> <origin>
//	PROBE trace <tag> <entity number> <fraction>
//	PROBE call <time>
//	PROBE death <tag> <time> <self> <argument number>
//	PROBE ended <tag> <time>
//	PROBE after <time> <isdefined near> <far> <near body> <far body>
//	PROBE spawn <time> <number>
//	PROBE done <time>
//	UO only.

main()
{
	precacheItem("mp40_mp");
	thread watch();
	maps\mp\gametypes\tdm::main();
}

entnum(e)
{
	if (!isdefined(e))
		return -1;
	return e getEntityNumber();
}

waiter(tag)
{
	self waittill("death", e);
	logPrint("PROBE death " + tag + " " + gettime() + " " + entnum(self) + " " + entnum(e) + "\n");
}

clone(bot, at)
{
	bot setOrigin(at);
	wait 0.05;
	return bot cloneplayer();
}

through(tag, at)
{
	t = bulletTrace(at + (0, 0, 60), at - (0, 0, 20), true, undefined);
	logPrint("PROBE trace " + tag + " " + entnum(t["entity"]) + " " + t["fraction"] + "\n");
}

after(near, far, body, farbody)
{
	logPrint("PROBE after " + gettime() + " " + isdefined(near) + " " + isdefined(far) + " " + isdefined(body) + " " + isdefined(farbody) + "\n");
}

ender(tag)
{
	self endon("death");
	for (;;)
		wait 10;
}

ended(ent, tag)
{
	ent thread ender(tag);
	ent waittill("death");
	wait 0;
	logPrint("PROBE ended " + tag + " " + gettime() + "\n");
}

watch()
{
	wait 1;
	vehs = getentarray("script_vehicle", "classname");
	veh = undefined;
	for (i = 0; i < vehs.size; i++)
		if (!isdefined(veh) || vehs[i] getEntityNumber() < veh getEntityNumber())
			veh = vehs[i];
	if (!isdefined(veh))
	{
		logPrint("PROBE novehicle\n");
		return;
	}
	logPrint("PROBE vehicle " + veh getEntityNumber() + " " + veh.vehicletype + " " + veh.origin + "\n");
	wait 5;
	bot = addtestclient();
	if (!isdefined(bot))
	{
		logPrint("PROBE nobot\n");
		return;
	}
	wait 0.5;
	bot.sessionteam = "allies";
	bot.sessionstate = "playing";
	bot spawn(veh.origin + (0, 0, 120), (0, 0, 0));
	bot giveWeapon("mp40_mp");
	near = bot dropItem("mp40_mp");
	bot setOrigin(veh.origin + (512, 0, 120));
	bot giveWeapon("mp40_mp");
	far = bot dropItem("mp40_mp");
	if (!isdefined(near) || !isdefined(far))
	{
		logPrint("PROBE nodrop\n");
		return;
	}
	body = clone(bot, veh.origin + (100, 60, 60));
	farbody = clone(bot, veh.origin + (512, 60, 60));
	bot setOrigin(veh.origin + (0, 1024, 120));
	near thread waiter("near");
	far thread waiter("far");
	body thread waiter("body");
	farbody thread waiter("farbody");
	level thread ended(near, "near");
	level thread ended(body, "body");
	wait 1;
	logPrint("PROBE item near " + entnum(near) + " " + near.origin + "\n");
	logPrint("PROBE item far " + entnum(far) + " " + far.origin + "\n");
	logPrint("PROBE body near " + entnum(body) + " " + body.origin + "\n");
	logPrint("PROBE body far " + entnum(farbody) + " " + farbody.origin + "\n");
	through("body", farbody.origin);
	through("beside", farbody.origin + (0, 40, 0));
	logPrint("PROBE call " + gettime() + "\n");
	veh clearVehiclePosition();
	after(near, far, body, farbody);
	wait 0.05;
	after(near, far, body, farbody);
	for (i = 0; i < 4; i++)
	{
		e = spawn("script_origin", (0, 0, 0));
		logPrint("PROBE spawn " + gettime() + " " + e getEntityNumber() + "\n");
		wait 0.05;
	}
	after(near, far, body, farbody);
	logPrint("PROBE done " + gettime() + "\n");
}
