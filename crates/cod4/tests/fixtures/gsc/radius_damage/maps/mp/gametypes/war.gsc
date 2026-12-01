// vcod's script radiusDamage probe for mp_crash (docs/research/cod4-combat.md
// 10.10.1), run by tools/run_probe_cod4_gsc.sh: no client, everything in the
// open air over the map's middle. A sedan script model `car` (not open to
// damage at first) and model-less script models open to damage around it;
// each phase sets off one `radiusDamage` and logs every `damage` notify in
// the order it came:
//   line    the blast 120 off the car's side; `behind` past the car on that
//           line, `aside` as far off the other way
//   car     the car open to damage too, the same blast
//   method  `car radiusDamage(...)`: the car is the inflictor and ignored
//   args    the attacker, means of death and weapon passed
//   order   three targets spawned in turn, then the first moved, a blast each
//   pass    script traces along y by a model-less script model `pt`: through
//           its origin, beside it by dx and dz, and ending short of it
//   shield  `pt` on the line from a blast to a target past it
main()
{
	precacheModel( "vehicle_80s_sedan1_red_destructible_mp" );
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::cb;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::cb;
	level thread run();
}

cb() {}

vecStr( v )
{
	return v[0] + " " + v[1] + " " + v[2];
}

target( name, at )
{
	t = spawn( "script_model", at );
	t.name = name;
	t setCanDamage( true );
	t.health = 100000;
	t thread watch();
	return t;
}

watch()
{
	self endon( "death" );
	for ( ;; )
	{
		self waittill( "damage", damage, attacker, dir, point, type, modelName, tagName, partName, iDFlags );
		who = "undefined";
		if ( isDefined( attacker ) )
			who = attacker.classname;
		logPrint( "PROBE radius damage " + level.phase + " " + self.name + " " + damage + " " + who + " " + type + " " + vecStr( point ) + " dir " + vecStr( dir ) + " names " + modelName + "|" + tagName + "|" + partName + " flags " + iDFlags + "\n" );
	}
}

phase( name )
{
	level.phase = name;
	logPrint( "PROBE radius phase " + name + "\n" );
}

run()
{
	wait 0.05;
	mid = ( 429, 126, 1500 );
	car = spawn( "script_model", mid );
	car setModel( "vehicle_80s_sedan1_red_destructible_mp" );
	car.name = "car";
	blast = mid + ( 0, -120, 30 );
	behind = target( "behind", mid + ( 0, 120, 30 ) );
	aside = target( "aside", mid + ( 0, -360, 30 ) );
	wait 0.05;
	logPrint( "PROBE radius trace " + bulletTracePassed( blast, behind.origin, false, undefined ) + " " + bulletTracePassed( blast, aside.origin, false, undefined ) + "\n" );

	phase( "line" );
	radiusDamage( blast, 300, 200, 50 );
	wait 0.05;

	phase( "car" );
	car setCanDamage( true );
	car.health = 100000;
	car thread watch();
	radiusDamage( blast, 300, 200, 50 );
	wait 0.05;

	phase( "method" );
	car radiusDamage( blast, 300, 200, 50 );
	wait 0.05;

	phase( "args" );
	radiusDamage( blast, 300, 200, 50, aside, "MOD_GRENADE_SPLASH", "frag_grenade_mp" );
	wait 0.05;

	car delete();
	behind delete();
	aside delete();
	wait 0.05;

	phase( "order" );
	o1 = target( "o1", mid + ( 100, 0, 0 ) );
	o2 = target( "o2", mid + ( -100, 0, 0 ) );
	o3 = target( "o3", mid + ( 0, 100, 0 ) );
	wait 0.05;
	radiusDamage( mid, 300, 200, 50 );
	wait 0.05;

	phase( "moved" );
	o1.origin = mid + ( 0, -100, 0 );
	wait 0.05;
	radiusDamage( mid, 300, 200, 50 );
	wait 0.05;
	o1 delete();
	o2 delete();
	o3 delete();

	phase( "pass" );
	p = mid + ( 0, 0, 40 );
	pt = spawn( "script_model", p );
	wait 0.05;
	offsets = [];
	offsets[0] = ( 0, 0, 0 );
	offsets[1] = ( 0.01, 0, 0 );
	offsets[2] = ( 0.1, 0, 0 );
	offsets[3] = ( 0.5, 0, 0 );
	offsets[4] = ( 0.99, 0, 0 );
	offsets[5] = ( 1.5, 0, 0 );
	offsets[6] = ( 0, 0, 0.5 );
	offsets[7] = ( 0, 0, -0.5 );
	offsets[8] = ( -0.5, 0, 0 );
	for ( i = 0; i < offsets.size; i++ )
		passRow( "past " + vecStr( offsets[i] ), p + offsets[i] + ( 0, -150, 0 ), p + offsets[i] + ( 0, 150, 0 ), pt );
	ends = [];
	ends[0] = ( 0, 0, 0 );
	ends[1] = ( 0, -0.1, 0 );
	ends[2] = ( 0, -0.2, 0 );
	ends[3] = ( 0, -0.5, 0 );
	ends[4] = ( 0.5, 0, 0 );
	ends[5] = ( 0, -0.9, 0 );
	ends[6] = ( 0, -0.99, 0 );
	ends[7] = ( 0, -1.01, 0 );
	ends[8] = ( 0, -1.5, 0 );
	ends[9] = ( 0.01, -0.5, 0 );
	for ( i = 0; i < ends.size; i++ )
		passRow( "end " + vecStr( ends[i] ), p + ( 0, -150, 0 ), p + ends[i], pt );
	// Other axes and directions: from x and z, a diagonal, a start beside.
	passRow( "x -0.5", p + ( -150, 0, 0 ), p + ( -0.5, 0, 0 ), pt );
	passRow( "z -0.5", p + ( 0, 0, -150 ), p + ( 0, 0, -0.5 ), pt );
	passRow( "z+ 0.5", p + ( 0, 0, 150 ), p + ( 0, 0, 0.5 ), pt );
	passRow( "diag", p + ( -100, -100, -100 ), p + ( 100, 100, 100 ), pt );
	passRow( "diag -0.3", p + ( -100, -100, -100 ), p + ( -0.3, -0.3, -0.3 ), pt );
	passRow( "start 0.5", p + ( 0, 0.5, 0 ), p + ( 0, 150, 0 ), pt );
	passRow( "start -0.5", p + ( 0, -0.5, 0 ), p + ( 0, 150, 0 ), pt );

	phase( "shield" );
	far = target( "far", p + ( 0, 150, 0 ) );
	wait 0.05;
	radiusDamage( p + ( 0, -150, 0 ), 400, 200, 50 );
	wait 0.05;
	logPrint( "PROBE radius done\n" );
}

// One trace pair from `a` to `b`: bulletTracePassed, then bulletTrace's
// fraction and whether it met `pt`.
passRow( name, a, b, pt )
{
	t = bulletTrace( a, b, false, undefined );
	met = 0;
	if ( isDefined( t["entity"] ) && t["entity"] == pt )
		met = 1;
	logPrint( "PROBE radius pass " + name + " " + bulletTracePassed( a, b, false, undefined ) + " " + t["fraction"] + " " + met + "\n" );
}
