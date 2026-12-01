// vcod's C4 blast probe for mp_crash (docs/research/cod4-collision.md
// 3.4.1.5), loaded over the map's own effects script under an fs_game as
// the C4 shot probe is. The player named `shooter` (axis) throws a C4
// (cod4_probe --class specops_mp,0 --script sticky --weapon 38). Once it
// rests, the dvar vcod_c4blast picks the run:
//   frag    the gunner (allies) stands 60 units to the C4's side and throws
//           a frag along a line past it (--script frag --aim-z -40): the
//           frag bursts beside the C4, which logs the blast's `damage`.
//   knife   the gunner stands 18 units off the C4 with the shooter beyond it
//           on one line, so his view at -600 under the shooter's origin
//           (--script melee --aim-z -600) meets the C4 inside the melee's
//           64 units.
//   shield  the gunner throws a C4 too (--class specops_mp,0 --script sticky
//           --weapon 38); the probe moves it 40 units off the shooter's C4,
//           spawns two model-less script models open to damage, `onLine` 20
//           past the shooter's C4 on the line from the gunner's and `aside`
//           20 to its side, and detonates the gunner's C4: the shooter's
//           lies between the blast and `onLine` alone.
// Every `damage` notify on the C4s and the script models is logged with the
// time, as are each grenade's `explode` point and `death`.

main()
{
	level.c4blast = getDvar( "vcod_c4blast" );
	level thread onConnect();
}

onConnect()
{
	for ( ;; )
	{
		level waittill( "connected", player );
		if ( player.name == "shooter" )
			player thread onThrower();
		else if ( player.name == "gunner" )
		{
			level.gunner = player;
			player thread watchGunner();
		}
	}
}

onThrower()
{
	self endon( "disconnect" );
	self waittill( "spawned_player" );
	self waittill( "grenade_fire", c4, name );
	logPrint( "PROBE c4blast fire " + getTime() + " " + name + " " + c4 getEntityNumber() + " mode " + level.c4blast + "\n" );
	c4 thread watchDamage( "c4" );
	if ( !waitRest( c4 ) )
		return;
	logPrint( "PROBE c4blast rest " + getTime() + " " + vecStr( c4.origin ) + " " + vecStr( c4.angles ) + "\n" );
	if ( !isDefined( level.gunner ) )
	{
		logPrint( "PROBE c4blast no_gunner\n" );
		return;
	}
	if ( level.c4blast == "frag" )
		self placeFrag( c4 );
	else if ( level.c4blast == "knife" )
		self placeKnife( c4 );
	else if ( level.c4blast == "shield" )
		self shield( c4 );
}

// True once `g` has held still for a few frames, false when it went.
waitRest( g )
{
	last = g.origin;
	for ( i = 0; i < 40; i++ )
	{
		wait 0.05;
		if ( !isDefined( g ) )
			return false;
		if ( g.origin == last && i > 4 )
			return true;
		last = g.origin;
	}
	return true;
}

placeFrag( c4 )
{
	for ( k = 0; k < 16; k++ )
	{
		yaw = k * 22.5;
		d = ( cos( yaw ), sin( yaw ), 0 );
		e = ( 0 - sin( yaw ), cos( yaw ), 0 );
		z = c4.origin[2];
		g = floorAt( c4.origin + e * 60 - d * 40, z );
		t = floorAt( c4.origin + e * 60 + d * 200, z );
		m = floorAt( c4.origin + e * 60 + d * 80, z );
		if ( !isDefined( g ) || !isDefined( t ) || !isDefined( m ) )
			continue;
		if ( !bulletTracePassed( g + ( 0, 0, 30 ), t + ( 0, 0, 30 ), 0, undefined ) )
			continue;
		if ( !bulletTracePassed( c4.origin + ( 0, 0, 10 ), m + ( 0, 0, 10 ), 0, undefined ) )
			continue;
		self setOrigin( t );
		level.gunner setOrigin( g );
		logPrint( "PROBE c4blast placed " + getTime() + " yaw " + yaw + " gunner " + vecStr( g ) + " shooter " + vecStr( t ) + "\n" );
		return;
	}
	logPrint( "PROBE c4blast no_line\n" );
}

placeKnife( c4 )
{
	aimz = -600;
	for ( k = 0; k < 16; k++ )
	{
		yaw = k * 22.5;
		d = ( cos( yaw ), sin( yaw ), 0 );
		g = floorAt( c4.origin - d * 18, c4.origin[2] );
		if ( !isDefined( g ) )
			continue;
		eye = g + ( 0, 0, 60 );
		p = c4.origin + ( 0, 0, 1 );
		slope = ( eye[2] - p[2] ) / 18;
		t = floorAt( g + d * ( ( eye[2] - g[2] - aimz ) / slope ), g[2] );
		if ( !isDefined( t ) )
			continue;
		t = floorAt( g + d * ( ( eye[2] - t[2] - aimz ) / slope ), t[2] );
		if ( !isDefined( t ) )
			continue;
		r = bulletTrace( eye, eye + vectorNormalize( p - eye ) * 64, 0, level.gunner );
		if ( !isDefined( r["entity"] ) || r["entity"] != c4 )
			continue;
		self setOrigin( t );
		level.gunner setOrigin( g );
		logPrint( "PROBE c4blast placed " + getTime() + " yaw " + yaw + " gunner " + vecStr( g ) + " shooter " + vecStr( t ) + " reach " + ( r["fraction"] * 64 ) + "\n" );
		return;
	}
	logPrint( "PROBE c4blast no_line\n" );
}

shield( b )
{
	for ( i = 0; i < 200 && !isDefined( level.gunnerC4 ); i++ )
		wait 0.05;
	a = level.gunnerC4;
	if ( !isDefined( a ) || !waitRest( a ) )
	{
		logPrint( "PROBE c4blast no_second\n" );
		return;
	}
	logPrint( "PROBE c4blast rest2 " + getTime() + " " + vecStr( a.origin ) + " " + vecStr( a.angles ) + "\n" );
	for ( k = 0; k < 16; k++ )
	{
		yaw = k * 22.5;
		d = ( cos( yaw ), sin( yaw ), 0 );
		e = ( 0 - sin( yaw ), cos( yaw ), 0 );
		f = floorAt( b.origin - d * 40, b.origin[2] );
		if ( !isDefined( f ) || distZ( f[2] + 1.5 - b.origin[2] ) > 0.5 )
			continue;
		from = ( f[0], f[1], b.origin[2] );
		onLine = b.origin + d * 20;
		aside = b.origin + e * 20;
		r = bulletTrace( from, onLine, 0, a );
		if ( !isDefined( r["entity"] ) || r["entity"] != b )
			continue;
		if ( !bulletTracePassed( from, aside, 0, a ) || !bulletTracePassed( b.origin + ( 0, 0, 30 ), onLine, 0, b ) )
			continue;
		a.origin = from;
		wait 0.1;
		logPrint( "PROBE c4blast moved " + getTime() + " yaw " + yaw + " " + vecStr( a.origin ) + " line " + r["fraction"] + "\n" );
		t1 = spawn( "script_model", onLine );
		t2 = spawn( "script_model", aside );
		t1 thread watchDamage( "onLine" );
		t2 thread watchDamage( "aside" );
		t1 setCanDamage( true );
		t2 setCanDamage( true );
		t1.health = 100000;
		t2.health = 100000;
		logPrint( "PROBE c4blast targets " + getTime() + " " + t1 getEntityNumber() + " " + vecStr( t1.origin ) + " " + t2 getEntityNumber() + " " + vecStr( t2.origin ) + "\n" );
		wait 0.1;
		logPrint( "PROBE c4blast detonate " + getTime() + "\n" );
		a detonate( level.gunner );
		wait 1;
		logPrint( "PROBE c4blast done\n" );
		return;
	}
	logPrint( "PROBE c4blast no_line\n" );
}

distZ( v )
{
	if ( v < 0 )
		return 0 - v;
	return v;
}

// The floor under `p` within 24 of `z`, or undefined.
floorAt( p, z )
{
	r = bulletTrace( ( p[0], p[1], z + 24 ), ( p[0], p[1], z - 24 ), 0, undefined );
	if ( r["fraction"] == 1 || isDefined( r["entity"] ) || r["normal"][2] < 0.9 )
		return undefined;
	if ( !bulletTracePassed( ( p[0], p[1], z + 24 ), ( p[0], p[1], z + 70 ), 0, undefined ) )
		return undefined;
	return r["position"];
}

vecStr( v )
{
	return v[0] + " " + v[1] + " " + v[2];
}

watchDamage( name )
{
	self thread watchDeath( name );
	self endon( "death" );
	for ( ;; )
	{
		self waittill( "damage", damage, attacker, dir, point, type, modelName, tagName, partName, iDFlags );
		who = "none";
		if ( isDefined( attacker ) && isPlayer( attacker ) )
			who = attacker.name;
		logPrint( "PROBE c4blast damage " + getTime() + " " + name + " " + damage + " " + who + " " + type + " " + vecStr( point ) + " dir " + vecStr( dir ) + " part " + partName + " flags " + iDFlags + "\n" );
	}
}

watchDeath( name )
{
	n = self getEntityNumber();
	self thread watchExplode( name );
	self waittill( "death" );
	logPrint( "PROBE c4blast death " + getTime() + " " + name + " " + n + "\n" );
	if ( name == "c4" && level.c4blast != "shield" )
	{
		wait 1;
		logPrint( "PROBE c4blast done\n" );
	}
}

watchExplode( name )
{
	self waittill( "explode", pos );
	logPrint( "PROBE c4blast explode " + getTime() + " " + name + " " + vecStr( pos ) + "\n" );
}

watchGunner()
{
	self endon( "disconnect" );
	self waittill( "grenade_fire", g, name );
	logPrint( "PROBE c4blast gfire " + getTime() + " " + name + " " + g getEntityNumber() + "\n" );
	if ( name == "c4_mp" )
	{
		level.gunnerC4 = g;
		g thread watchDamage( "c4b" );
		return;
	}
	g thread watchDeath( "frag" );
	for ( i = 0; i < 80; i++ )
	{
		if ( !isDefined( g ) )
			break;
		logPrint( "PROBE c4blast frag_at " + getTime() + " " + vecStr( g.origin ) + "\n" );
		wait 0.05;
	}
}
