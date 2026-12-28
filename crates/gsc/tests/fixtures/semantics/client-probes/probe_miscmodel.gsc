//	A static model (`misc_model`) in a locational trace's way
//	(docs/research/cod11-combat.md 2.7.2). Stock tdm, no client needed.
//
//	1 s in, each segment listed for the map is traced with `bulletTrace`
//	(hitting characters). The world alone meets none of them. Each runs
//	into one placement where a clip that walks its collision surfaces one
//	at a time, each culled by its stored bounds short of the best fraction
//	so far, meets another point than a clip of every triangle at once:
//	the surface that would win is walked later and its bounds are entered
//	past the earlier surface's hit, or the triangle that would win lies
//	outside its surface's bounds. The first two of each map are controls,
//	a drop onto a placement both clips agree on.
//
//	UO's mp_foy asks another question: which placements the clip map holds
//	(docs/research/xmodel-v14-format.md 5.3.2.3). Each prop takes two drops,
//	through its middle and beside it: six props ahead of entity block 1123,
//	whose empty value ends the clip map's pass, and six past it.
//
//	PROBE mtrace <time> <segment> <entity number or -1> <fraction> <normal> <position>
//	PROBE mdone <time>

main()
{
	thread traces(getcvar("mapname"));
	maps\mp\gametypes\tdm::main();
}

entnum(e)
{
	if (!isdefined(e))
		return -1;
	return e getEntityNumber();
}

//	Start and end in turn, in the world.
segs(map)
{
	s = [];
	if (map == "mp_depot")
	{
		// controls: the boxcar (placement 54) and the flatcar (49)
		s[s.size] = (-2462, -1437, 222);
		s[s.size] = (-2462, -1437, -24);
		s[s.size] = (-2556, -1737, 222);
		s[s.size] = (-2556, -1737, -24);
		// a later surface's bounds entered past an earlier one's hit
		s[s.size] = (-2571.75, -1483.75, 7.5);
		s[s.size] = (-2560.625, -1486.125, 70.5);
		s[s.size] = (-2485.875, -1781.25, 14.125);
		s[s.size] = (-2487.125, -1782.625, 33);
		s[s.size] = (-370.5, 811.75, 15.25);
		s[s.size] = (-367.5, 847.375, 26.125);
		s[s.size] = (-439.875, 1304.375, 23.625);
		s[s.size] = (-419.5, 1321.75, 24.75);
		s[s.size] = (-619.75, 605, 179.875);
		s[s.size] = (-621, 638.625, 196);
		s[s.size] = (-2094.625, 1580.625, 126);
		s[s.size] = (-2096, 1567, 157.875);
		// the triangle met at once lies outside its surface's bounds
		s[s.size] = (-2084.5, 1543.75, 152.125);
		s[s.size] = (-2096.875, 1569.625, 155.375);
		s[s.size] = (-2089.625, 1276.5, 143.375);
		s[s.size] = (-2097.875, 1265.75, 159.25);
		s[s.size] = (-2650.125, -1416.75, 109.125);
		s[s.size] = (-2647.5, -1449, 134.625);
		s[s.size] = (-618.75, 625.125, 164.875);
		s[s.size] = (-621.125, 638, 199.875);
	}
	else if (map == "mp_chateau")
	{
		// controls: the truck (placement 0) and the staff car (7)
		s[s.size] = (1575, 637, 344);
		s[s.size] = (1575, 637, 148);
		s[s.size] = (-281, 1099, 311);
		s[s.size] = (-281, 1099, 115);
		// a sliver of the truck's cab, under a thousandth of a square unit
		s[s.size] = (1580.125, 592.625, 246.5);
		s[s.size] = (1593.125, 581.25, 196.375);
	}
	else if (map == "mp_foy")
	{
		// blocks 1119, 695, 807, 667, 990 and 109
		s = drops(s, (-746.8, 84.3, 236.2), 276, 28.1);
		s = drops(s, (-1732, 12216.7, 407.8), 624, 151);
		s = drops(s, (3400.4, -7510.5, 160), 400, 157.6);
		s = drops(s, (-2393.1, 6387.8, 49.7), 251, -35);
		s = drops(s, (4284, -1483.9, 288), 266, 31.4);
		s = drops(s, (-1348.6, -5940.6, 269.6), 398, 193.3);
		// blocks 2079, 1148, 1264, 1390, 1375 and 1211
		s = drops(s, (2393.3, 427.9, 91.9), 260, 38);
		s = drops(s, (-6065, -8962.3, 777.4), 726, 167);
		s = drops(s, (-1737.8, 8021.9, 227.2), 239, 25.2);
		s = drops(s, (-431.7, -2227.2, 77.1), 270, 29.4);
		s = drops(s, (2463, -1666, 251.7), 248, 27.5);
		s = drops(s, (-935, -7423.5, 336.9), 403, 185);
	}
	return s;
}

//	`down` from `top` through a prop's middle, and again `beside` it in x.
drops(s, top, down, beside)
{
	for (i = 0; i < 2; i++)
	{
		p = top + (beside * i, 0, 0);
		s[s.size] = p;
		s[s.size] = p - (0, 0, down);
	}
	return s;
}

traces(map)
{
	wait 1;
	s = segs(map);
	for (i = 0; i + 1 < s.size; i += 2)
	{
		tr = bullettrace(s[i], s[i + 1], true, undefined);
		logPrint("PROBE mtrace " + gettime() + " " + i / 2 + " " + entnum(tr["entity"]) + " " + tr["fraction"] + " " + tr["normal"] + " " + tr["position"] + "\n");
	}
	logPrint("PROBE mdone " + gettime() + "\n");
}
