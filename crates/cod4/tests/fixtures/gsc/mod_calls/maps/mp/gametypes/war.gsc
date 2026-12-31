// What the script functions a mod calls answer with on mp_crash (docs/research/cod4-gsc.md 9.5.3):
// anim lengths and root deltas, gametypes, maps, timed grenades, brush model middles. A number
// prints as its whole part and what is left of it, for more digits than `%g` gives. No client joins.
//   DEVELOPER=0 PROBE_UNTIL='PROBE done' COD4_HOME=<abs path, no +> \
//   tools/run_probe_cod4_gsc.sh crates/cod4/tests/fixtures/gsc/mod_calls/maps/mp/gametypes/war.gsc
#using_animtree("multiplayer");
main()
{
	level.script = getDvar("mapname");
	level.callbackStartGameType = ::nothing;
	level.callbackPlayerConnect = ::nothing;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	precacheItem("m16_mp");
	precacheItem("claymore_mp");
	precacheItem("frag_grenade_mp");
	precacheItem("c4_mp");
	level thread run();
}

nothing(a, b, c, d, e, f, g, h, i, j)
{
}

f(x)
{
	i = int(x);
	return "" + i + "+" + (x - i);
}

v(x)
{
	return f(x[0]) + "," + f(x[1]) + "," + f(x[2]);
}

p(name, x)
{
	logPrint("PROBE " + name + " " + x + "\n");
}

clip(name, a)
{
	p(name + " length", f(getAnimLength(a)));
	p(name + " move", v(getMoveDelta(a)));
	p(name + " move.25", v(getMoveDelta(a, 0.25)));
	p(name + " move.25-.7", v(getMoveDelta(a, 0.25, 0.7)));
	p(name + " move.8-.3", v(getMoveDelta(a, 0.8, 0.3)));
	p(name + " yaw", f(getAngleDelta(a)));
	p(name + " yaw.25", f(getAngleDelta(a, 0.25)));
	p(name + " yaw.25-.7", f(getAngleDelta(a, 0.25, 0.7)));
	p(name + " yaw.8-.3", f(getAngleDelta(a, 0.8, 0.3)));
}

run()
{
	clip("pb_prone_crawl_left", %pb_prone_crawl_left);
	clip("pb_stand_death_frontspin", %pb_stand_death_frontspin);
	clip("pl_crouchturn_90right", %pl_crouchturn_90right);
	clip("pb_climbup", %pb_climbup);
	clip("pt_stand_shoot", %pt_stand_shoot);
	p("branch", v(getMoveDelta(%torso)) + " " + getAngleDelta(%torso));
	p("gametypes", isValidGameType("dm") + " " + isValidGameType("DM") + " " + isValidGameType("nosuch") + " " + isValidGameType("_teams") + " " + isValidGameType("") + " " + isDefined(isValidGameType()));
	p("maps", mapExists("mp_crash") + " " + mapExists("MP_crash") + " " + mapExists("nosuch") + " " + mapExists("") + " " + isDefined(mapExists()));
	w = [];
	w[w.size] = "m16_mp";
	w[w.size] = "claymore_mp";
	w[w.size] = "frag_grenade_mp";
	w[w.size] = "c4_mp";
	w[w.size] = "rpg_mp";
	w[w.size] = "none";
	s = "";
	for (k = 0; k < w.size; k++)
		s += w[k] + "=" + isWeaponDetonationTimed(w[k]) + " ";
	p("timed", s);
	c = getentarray("script_brushmodel", "classname");
	p("bmodels", c.size);
	for (k = 0; k < c.size && k < 4; k++)
		p("center", v(getBrushModelCenter(c[k])) + " at " + c[k].origin);
	c = getentarray("trigger_multiple", "classname");
	for (k = 0; k < c.size && k < 4; k++)
		p("trigger", v(getBrushModelCenter(c[k])) + " at " + c[k].origin);
	c = getentarray("trigger_hurt", "classname");
	for (k = 0; k < c.size && k < 4; k++)
		p("trigger_hurt", v(getBrushModelCenter(c[k])) + " at " + c[k].origin);
	o = spawn("script_origin", (10.3, 20.7, 30.1));
	p("origin", v(getBrushModelCenter(o)));
	o = spawn("script_model", (10.3, 20.7, 30.1));
	p("model0", v(getBrushModelCenter(o)));
	o setModel("vehicle_80s_sedan1_silv_destructible_mp");
	p("model", v(getBrushModelCenter(o)));
	p("clan", o getClanId() + "|" + o getClanName() + "|");
	p("done", 1);
}
